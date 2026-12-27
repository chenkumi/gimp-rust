//! XCF 裡的非破壞性濾鏡:我們的程序與參數 ↔ GIMP 的運算名稱、屬性型別與單位。
//!
//! 對照的依據是 GIMP 3 自己寫出的 XCF(每個運算各套一次再解析)與 GIMP(GPL-3.0-or-later)的
//! `app/xcf/xcf-save.c` / `xcf-load.c`(`PROP_FILTER_ARGUMENT` 的型別)、`app/operations/gimp*config.c`
//! (色階、曲線、色相飽和度、色彩平衡、亮度對比以序列化的設定文字存成 `config` 屬性)。
//!
//! 未對齊:`gimp:equalize`、`gimp:white-balance` 在 GIMP 不能當非破壞性濾鏡,照我們的名稱寫出(GIMP 開檔時丟掉)。

use gimp_engine::extension::Args;
use gimp_engine::{Rgba, Value};

use crate::colorprocs::{curve_points, curve_samples_typed, CURVE_CHANNELS};

/// 一個 `PROP_FILTER_ARGUMENT` 的值。
#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    Int(i32),
    Uint(u32),
    Enum(i32),
    Bool(bool),
    Float(f32),
    String(String),
    /// `R'G'B'A float`。
    Color([f32; 4]),
    Config(String),
}

#[derive(Clone, Copy)]
enum Kind {
    I,
    U,
    E,
    B,
    F,
}
use Kind::{B, E, F, I, U};

/// 參數名稱與我們相同的 GEGL / GIMP 運算:(我們的程序, GIMP 的運算, 屬性與型別)。
const SAME: &[(&str, &str, &[(&str, Kind)])] = &[
    ("gegl:alien-map", "gegl:alien-map", &[("color-model", E), ("cpn-1-frequency", F), ("cpn-2-frequency", F), ("cpn-3-frequency", F), ("cpn-1-phaseshift", F), ("cpn-2-phaseshift", F), ("cpn-3-phaseshift", F), ("cpn-1-keep", B), ("cpn-2-keep", B), ("cpn-3-keep", B)]),
    ("gegl:color-enhance", "gegl:color-enhance", &[]),
    ("gegl:color-rotate", "gegl:color-rotate", &[("src-clockwise", B), ("src-from", F), ("src-to", F), ("dest-clockwise", B), ("dest-from", F), ("dest-to", F), ("threshold", F), ("gray-mode", E), ("hue", F), ("saturation", F)]),
    ("gegl:hue-chroma", "gegl:hue-chroma", &[("hue", F), ("chroma", F), ("lightness", F)]),
    ("gegl:noise-slur", "gegl:noise-slur", &[("pct-random", F), ("repeat", I), ("seed", U)]),
    ("gegl:red-eye-removal", "gegl:red-eye-removal", &[("threshold", F)]),
    ("gegl:reinhard05", "gegl:reinhard05", &[("brightness", F), ("chromatic", F), ("light", F)]),
    ("gegl:rgb-clip", "gegl:rgb-clip", &[("clip-low", B), ("low-limit", F), ("clip-high", B), ("high-limit", F)]),
    ("gegl:saturation", "gegl:saturation", &[("scale", F), ("colorspace", E)]),
    ("gegl:sepia", "gegl:sepia", &[("scale", F), ("srgb", B)]),
    ("gegl:stretch-contrast-hsv", "gegl:stretch-contrast-hsv", &[]),
    ("gegl:video-degradation", "gegl:video-degradation", &[("pattern", E), ("additive", B), ("rotated", B)]),
    ("gimp:channel-mixer", "gegl:channel-mixer", &[("preserve-luminosity", B), ("rr-gain", F), ("rg-gain", F), ("rb-gain", F), ("gr-gain", F), ("gg-gain", F), ("gb-gain", F), ("br-gain", F), ("bg-gain", F), ("bb-gain", F)]),
    ("gimp:color-temperature", "gegl:color-temperature", &[("original-temperature", F), ("intended-temperature", F)]),
    ("gimp:desaturate", "gimp:desaturate", &[("mode", E)]),
    ("gimp:drop-shadow", "gegl:dropshadow", &[("x", F), ("y", F), ("radius", F), ("grow-shape", E), ("grow-radius", F), ("opacity", F)]),
    ("gimp:color-overlay", "gegl:color-overlay", &[]),
    ("gimp:inner-glow", "gegl:inner-glow", &[("x", F), ("y", F), ("radius", F), ("grow-shape", E), ("grow-radius", F), ("opacity", F), ("cover", F)]),
    ("gimp:edge", "gegl:edge", &[("algorithm", E), ("amount", F), ("border-behavior", E)]),
    ("gimp:edge-laplace", "gegl:edge-laplace", &[]),
    ("gimp:edge-sobel", "gegl:edge-sobel", &[("horizontal", B), ("vertical", B), ("keep-sign", B)]),
    ("gimp:emboss", "gegl:emboss", &[("type", E), ("azimuth", F), ("elevation", F), ("depth", I)]),
    ("gimp:exposure", "gegl:exposure", &[("black-level", F), ("exposure", F)]),
    ("gimp:high-pass", "gegl:high-pass", &[("std-dev", F), ("contrast", F)]),
    ("gimp:invert", "gegl:invert-gamma", &[]),
    ("gimp:linear-invert", "gegl:invert-linear", &[]),
    ("gimp:value-invert", "gegl:value-invert", &[]),
    ("gimp:long-shadow", "gegl:long-shadow", &[("style", E), ("angle", F), ("length", F), ("midpoint", F), ("midpoint-rel", F), ("composition", E)]),
    ("gimp:mean-curvature-blur", "gegl:mean-curvature-blur", &[("iterations", I)]),
    ("gimp:median-blur", "gegl:median-blur", &[("neighborhood", E), ("radius", I), ("percentile", F), ("alpha-percentile", F), ("abyss-policy", E), ("high-precision", B)]),
    ("gimp:mono-mixer", "gegl:mono-mixer", &[("preserve-luminosity", B), ("red", F), ("green", F), ("blue", F)]),
    ("gimp:motion-blur-circular", "gegl:motion-blur-circular", &[("center-x", F), ("center-y", F), ("angle", F)]),
    ("gimp:motion-blur-linear", "gegl:motion-blur-linear", &[("length", F), ("angle", F)]),
    ("gimp:motion-blur-zoom", "gegl:motion-blur-zoom", &[("center-x", F), ("center-y", F), ("factor", F)]),
    ("gimp:noise-cie-lch", "gegl:noise-cie-lch", &[("holdness", I), ("lightness-distance", F), ("chroma-distance", F), ("hue-distance", F), ("seed", U)]),
    ("gimp:noise-hsv", "gegl:noise-hsv", &[("holdness", I), ("hue-distance", F), ("saturation-distance", F), ("value-distance", F), ("seed", U)]),
    ("gimp:noise-hurl", "gegl:noise-hurl", &[("pct-random", F), ("repeat", I), ("seed", U)]),
    ("gimp:noise-pick", "gegl:noise-pick", &[("pct-random", F), ("repeat", I), ("seed", U)]),
    ("gimp:noise-reduction", "gegl:noise-reduction", &[("iterations", I)]),
    ("gimp:noise-rgb", "gegl:noise-rgb", &[("correlated", B), ("independent", B), ("linear", B), ("gaussian", B), ("red", F), ("green", F), ("blue", F), ("alpha", F), ("seed", U)]),
    ("gimp:noise-spread", "gegl:noise-spread", &[("amount-x", I), ("amount-y", I), ("seed", U)]),
    ("gimp:offset", "gimp:offset", &[("type", E), ("x", I), ("y", I)]),
    ("gimp:pixelize", "gegl:pixelize", &[("size-x", I), ("size-y", I), ("offset-x", I), ("offset-y", I), ("norm", E), ("ratio-x", F), ("ratio-y", F)]),
    ("gimp:polar-coordinates", "gegl:polar-coordinates", &[("depth", F), ("angle", F), ("bw", B), ("top", B), ("polar", B), ("pole-x", I), ("pole-y", I), ("middle", B)]),
    ("gimp:posterize", "gimp:posterize", &[("levels", I)]),
    ("gimp:ripple", "gegl:ripple", &[("amplitude", F), ("period", F), ("phi", F), ("angle", F), ("sampler-type", E), ("wave-type", E), ("abyss-policy", E), ("tileable", B)]),
    ("gimp:shadows-highlights", "gegl:shadows-highlights", &[("shadows", F), ("highlights", F), ("whitepoint", F), ("radius", F), ("compress", F), ("shadows-ccorrect", F), ("highlights-ccorrect", F)]),
    ("gimp:spherize", "gegl:spherize", &[("mode", E), ("angle-of-view", F), ("curvature", F), ("amount", F), ("sampler-type", E)]),
    ("gimp:stretch-contrast", "gegl:stretch-contrast", &[("keep-colors", B), ("perceptual", B)]),
    ("gimp:threshold-alpha", "gimp:threshold-alpha", &[("value", F)]),
    ("gimp:unsharp-mask", "gegl:unsharp-mask", &[("std-dev", F), ("scale", F), ("threshold", F)]),
    ("gimp:vignette", "gegl:vignette", &[("shape", E), ("radius", F), ("softness", F), ("gamma", F), ("proportion", F), ("squeeze", F), ("x", F), ("y", F), ("rotation", F)]),
    ("gimp:waves", "gegl:waves", &[("x", F), ("y", F), ("amplitude", F), ("period", F), ("phi", F), ("aspect", F), ("sampler-type", E), ("clamp", B)]),
    ("gimp:whirl-pinch", "gegl:whirl-pinch", &[("whirl", F), ("pinch", F), ("radius", F)]),
    ("gimp:checkerboard", "gegl:checkerboard", &[("x", I), ("y", I), ("x-offset", I), ("y-offset", I)]),
    ("gimp:shift", "gegl:shift", &[("shift", I), ("direction", E), ("seed", U)]),
    ("gimp:antialias", "gegl:antialias", &[]),
    ("gimp:snn-mean", "gegl:snn-mean", &[("radius", I), ("pairs", I)]),
    ("gimp:semi-flatten", "gimp:semi-flatten", &[]),
    ("gimp:difference-of-gaussians", "gegl:difference-of-gaussians", &[("radius1", F), ("radius2", F)]),
    ("gimp:image-gradient", "gegl:image-gradient", &[("output-mode", E)]),
    ("gimp:tile-seamless", "gegl:tile-seamless", &[]),
    ("gimp:bayer-matrix", "gegl:bayer-matrix", &[("subdivisions", I), ("x-scale", I), ("y-scale", I), ("rotation", E), ("reflect", B), ("amplitude", F), ("offset", F), ("exponent", F), ("x-offset", I), ("y-offset", I)]),
    ("gimp:sinus", "gegl:sinus", &[("x-scale", F), ("y-scale", F), ("complexity", F), ("seed", U), ("tiling", B), ("perturbation", B), ("blend-mode", E), ("blend-power", F), ("width", I), ("height", I)]),
    ("gimp:maze", "gegl:maze", &[("x", I), ("y", I), ("algorithm-type", E), ("tileable", B), ("seed", U)]),
    ("gimp:softglow", "gegl:softglow", &[("glow-radius", F), ("brightness", F), ("sharpness", F)]),
    ("gimp:photocopy", "gegl:photocopy", &[("mask-radius", F), ("sharpness", F), ("black", F), ("white", F)]),
    ("gimp:apply-lens", "gegl:apply-lens", &[("refraction-index", F), ("keep-surroundings", B)]),
    ("gimp:engrave", "gegl:engrave", &[("row-height", I), ("limit", B)]),
    ("gimp:newsprint", "gegl:newsprint", &[("color-model", E), ("pattern2", E), ("period2", F), ("angle2", F), ("pattern3", E), ("period3", F), ("angle3", F), ("pattern4", E), ("period4", F), ("angle4", F), ("pattern", E), ("period", F), ("angle", F), ("black-pullout", F), ("aa-samples", I), ("turbulence", F), ("blocksize", F), ("angleboost", F)]),
    ("gimp:value-propagate", "gegl:value-propagate", &[("mode", E), ("lower-threshold", F), ("upper-threshold", F), ("rate", F), ("top", B), ("left", B), ("right", B), ("bottom", B), ("value", B), ("alpha", B)]),
    ("gimp:fractal-trace", "gegl:fractal-trace", &[("fractal", E), ("x1", F), ("x2", F), ("y1", F), ("y2", F), ("jx", F), ("jy", F), ("depth", I), ("bailout", F), ("abyss-policy", E)]),
    ("gimp:illusion", "gegl:illusion", &[("division", I), ("illusion-type", E)]),
    ("gimp:little-planet", "gegl:stereographic-projection", &[("pan", F), ("tilt", F), ("spin", F), ("zoom", F), ("inverse", B), ("sampler-type", E)]),
    ("gimp:panorama-projection", "gegl:panorama-projection", &[("pan", F), ("tilt", F), ("spin", F), ("zoom", F), ("inverse", B), ("sampler-type", E), ("width", I), ("height", I)]),
    ("gimp:tile-paper", "gegl:tile-paper", &[("tile-width", I), ("tile-height", I), ("move-rate", F), ("wrap-around", B), ("fractional-type", E), ("centering", B), ("background-type", E), ("seed", U)]),
    ("gimp:convolution-matrix", "gegl:convolution-matrix", &[("a1", F), ("a2", F), ("a3", F), ("a4", F), ("a5", F), ("b1", F), ("b2", F), ("b3", F), ("b4", F), ("b5", F), ("c1", F), ("c2", F), ("c3", F), ("c4", F), ("c5", F), ("d1", F), ("d2", F), ("d3", F), ("d4", F), ("d5", F), ("e1", F), ("e2", F), ("e3", F), ("e4", F), ("e5", F), ("divisor", F), ("offset", F), ("red", B), ("green", B), ("blue", B), ("alpha", B), ("normalize", B), ("alpha-weight", B), ("border", E)]),
    ("gimp:distance-map", "gegl:distance-transform", &[("metric", E), ("edge-handling", E), ("threshold-lo", F), ("threshold-hi", F), ("averaging", I), ("normalize", B)]),
    ("gimp:normal-map", "gegl:normal-map", &[("scale", F), ("x-component", E), ("y-component", E), ("flip-x", B), ("flip-y", B), ("full-z", B), ("tileable", B)]),
    ("gimp:apply-canvas", "gegl:texturize-canvas", &[("direction", E), ("depth", I)]),
    ("gimp:tile-glass", "gegl:tile-glass", &[("tile-width", I), ("tile-height", I)]),
    ("gimp:slic", "gegl:slic", &[("cluster-size", I), ("compactness", I), ("iterations", I)]),
    ("gimp:waterpixels", "gegl:waterpixels", &[("size", I), ("smoothness", F), ("regularization", I), ("fill", E)]),
    ("gimp:focus-blur", "gegl:focus-blur", &[("blur-type", E), ("blur-radius", F), ("highlight-factor", F), ("highlight-threshold-low", F), ("highlight-threshold-high", F), ("shape", E), ("x", F), ("y", F), ("radius", F), ("focus", F), ("midpoint", F), ("aspect-ratio", F), ("rotation", F), ("high-quality", B)]),
    ("gimp:deinterlace", "gegl:deinterlace", &[("keep", E), ("orientation", E), ("size", I)]),
    ("gimp:edge-neon", "gegl:edge-neon", &[("radius", F), ("amount", F)]),
    ("gimp:cell-noise", "gegl:cell-noise", &[("scale", F), ("shape", F), ("rank", I), ("iterations", I), ("palettize", B), ("seed", U)]),
    ("gimp:simplex-noise", "gegl:simplex-noise", &[("scale", F), ("iterations", I), ("seed", U)]),
    ("gimp:diffraction-patterns", "gegl:diffraction-patterns", &[("red-frequency", F), ("green-frequency", F), ("blue-frequency", F), ("red-contours", F), ("green-contours", F), ("blue-contours", F), ("red-sedges", F), ("green-sedges", F), ("blue-sedges", F), ("brightness", F), ("scattering", F), ("polarization", F), ("width", I), ("height", I)]),
    ("gimp:linear-sinusoid", "gegl:linear-sinusoid", &[("x-period", F), ("y-period", F), ("x-amplitude", F), ("y-amplitude", F), ("x-phase", F), ("y-phase", F), ("angle", F), ("offset", F), ("exponent", F), ("x-offset", F), ("y-offset", F), ("rotation", F), ("supersampling", I)]),
    ("gimp:spiral", "gegl:spiral", &[("type", E), ("x", F), ("y", F), ("radius", F), ("base", F), ("balance", F), ("rotation", F), ("direction", E), ("width", I), ("height", I)]),
    ("gimp:bloom", "gegl:bloom", &[("threshold", F), ("softness", F), ("radius", F), ("strength", F), ("limit-exposure", B)]),
    ("gimp:bump-map", "gegl:bump-map", &[("type", E), ("compensate", B), ("invert", B), ("tiled", B), ("azimuth", F), ("elevation", F), ("depth", I), ("offset-x", I), ("offset-y", I), ("waterlevel", F), ("ambient", F)]),
    ("gimp:cartoon", "gegl:cartoon", &[("mask-radius", F), ("pct-black", F)]),
    ("gimp:cubism", "gegl:cubism", &[("tile-size", F), ("tile-saturation", F), ("seed", U)]),
    ("gimp:displace", "gegl:displace", &[("displace-mode", E), ("sampler-type", E), ("abyss-policy", E), ("amount-x", F), ("amount-y", F), ("center", B), ("center-x", F), ("center-y", F)]),
    ("gimp:gaussian-blur-selective", "gegl:gaussian-blur-selective", &[("blur-radius", F), ("max-delta", F)]),
    ("gimp:kaleidoscope", "gegl:mirrors", &[("m-angle", F), ("r-angle", F), ("n-segs", I), ("c-x", F), ("c-y", F), ("o-x", F), ("o-y", F), ("trim-x", F), ("trim-y", F), ("input-scale", F), ("warp", B)]),
    ("gimp:lens-blur", "gegl:lens-blur", &[("radius", F), ("highlight-factor", F), ("highlight-threshold-low", F), ("highlight-threshold-high", F), ("linear-mask", B)]),
    ("gimp:lens-distortion", "gegl:lens-distortion", &[("main", F), ("edge", F), ("zoom", F), ("x-shift", F), ("y-shift", F), ("brighten", F)]),
    ("gimp:lens-flare", "gegl:lens-flare", &[("pos-x", F), ("pos-y", F)]),
    ("gimp:mosaic", "gegl:mosaic", &[("tile-type", E), ("tile-size", F), ("tile-height", F), ("tile-neatness", F), ("color-variation", F), ("color-averaging", B), ("tile-surface", B), ("tile-allow-split", B), ("tile-spacing", F), ("light-dir", F), ("antialiasing", B), ("seed", U)]),
    ("gimp:noise-solid", "gegl:noise-solid", &[("x-size", F), ("y-size", F), ("detail", I), ("tileable", B), ("turbulent", B), ("seed", U), ("width", I), ("height", I)]),
    ("gimp:oilify", "gegl:oilify", &[("mask-radius", I), ("exponent", I), ("intensities", I), ("use-inten", B)]),
    ("gimp:perlin-noise", "gegl:perlin-noise", &[("alpha", F), ("scale", F), ("zoff", F), ("n", I)]),
    ("gimp:plasma", "gegl:plasma", &[("turbulence", F), ("seed", U)]),
    ("gimp:supernova", "gegl:supernova", &[("center-x", F), ("center-y", F), ("radius", I), ("spokes-count", I), ("random-hue", I), ("seed", U)]),
    ("gimp:variable-blur", "gegl:variable-blur", &[("radius", F), ("linear-mask", B), ("high-quality", B)]),
    ("gimp:wind", "gegl:wind", &[("style", E), ("direction", E), ("edge", E), ("threshold", I), ("strength", I), ("seed", U)]),
];

/// 我們的分量編號(R、G、B、A、HSV 三個、HSL 三個、Y'CbCr 三個)對到 `GeglComponentExtract`;HSL 色相就是 HSV 色相。
const COMPONENTS: [i32; 13] = [0, 1, 2, 20, 3, 4, 5, 3, 6, 7, 12, 13, 14];

/// `GimpTRCType` 的 perceptual:我們的色階與曲線都在感知(非線性)值上運算。
const TRC_PERCEPTUAL: i32 = 2;
const BALANCE_RANGES: [&str; 3] = ["shadows", "midtones", "highlights"];
const BALANCE_AXES: [&str; 3] = ["cyan-red", "magenta-green", "yellow-blue"];
const HUE_RANGES: [&str; 7] = ["all", "red", "yellow", "green", "cyan", "blue", "magenta"];
const LEVEL_CHANNELS: [&str; 5] = ["value", "red", "green", "blue", "alpha"];
/// 色階每個通道的欄位:(名稱, 我們的預設, 我們的單位 ÷ 它 = GIMP 的值)。
const LEVEL_FIELDS: [(&str, f64, f64); 5] = [("low-input", 0.0, 255.0), ("high-input", 255.0, 255.0), ("gamma", 1.0, 1.0), ("low-output", 0.0, 255.0), ("high-output", 255.0, 255.0)];

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Float(v) => Some(*v),
        Value::Int(v) => Some(*v as f64),
        Value::Bool(v) => Some(*v as i64 as f64),
        _ => None,
    }
}

fn get(args: &[(String, Value)], name: &str) -> Option<f64> {
    args.iter().find(|(k, _)| k.as_str() == name).and_then(|(_, v)| number(v))
}

fn color_of(args: &[(String, Value)], name: &str) -> Option<[f32; 4]> {
    args.iter().find(|(k, _)| k.as_str() == name).and_then(|(_, v)| match v {
        Value::Color(c) => Some([c.r, c.g, c.b, c.a]),
        _ => None,
    })
}

fn color_value(c: [f32; 4]) -> Value {
    Value::Color(Rgba { r: c[0], g: c[1], b: c[2], a: c[3] })
}

fn yes(v: f64) -> &'static str {
    if v != 0.0 { "yes" } else { "no" }
}

/// `gimp:gaussian-blur` 是三次方框模糊:每次半徑 `r` 時的標準差是 √(r(r+1))。
fn box_sigma(radius: f64) -> f64 {
    let r = if radius > 0.0 { (radius / 3.0).round().max(1.0) } else { 0.0 };
    (r * (r + 1.0)).sqrt()
}

/// GIMP 的 (運算名稱, 運算版本, 屬性)。對不上的程序照原名與原參數寫出。
pub fn to_gimp(name: &str, args: &[(String, Value)]) -> (String, &'static str, Vec<(String, Prop)>) {
    let v = |k: &str, d: f64| get(args, k).unwrap_or(d);
    let float = |k: &str, value: f64| (k.to_owned(), Prop::Float(value as f32));
    let done = |op: &str, props| (op.to_owned(), if op == "gegl:exposure" { "1:0" } else { "0:0" }, props);
    let config = |text: String| ("config".to_owned(), Prop::Config(format!("(time 0)\n{text}")));
    if let Some((_, op, table)) = SAME.iter().find(|(ours, ..)| *ours == name) {
        let mut props: Vec<(String, Prop)> = table
            .iter()
            .filter_map(|&(k, kind)| {
                let x = get(args, k)?;
                let prop = match kind {
                    I => Prop::Int(x.round() as i32),
                    U => Prop::Uint(x.round() as u32),
                    E => Prop::Enum(x.round() as i32),
                    B => Prop::Bool(x != 0.0),
                    F => Prop::Float(x as f32),
                };
                Some((k.to_owned(), prop))
            })
            .collect();
        for key in ["color", "color1", "color2", "fg-color", "bg-color", "joints-color", "light-color", "value", "background-color"] {
            if let Some(c) = color_of(args, key) {
                // 這兩個運算的背景色屬性叫 `background`。
                let gimp_key = if key == "bg-color" && matches!(name, "gimp:pixelize" | "gimp:lens-distortion") { "background" } else { key };
                props.push((gimp_key.into(), Prop::Color(c)));
            }
        }
        // 我們固定透明的背景色(GEGL 有自己的預設色)。
        match name {
            "gimp:cubism" if color_of(args, "bg-color").is_none() => props.push(("bg-color".into(), Prop::Color([0.0; 4]))),
            "gimp:lens-distortion" if color_of(args, "bg-color").is_none() => props.push(("background".into(), Prop::Color([0.0; 4]))),
            _ => {}
        }
        return done(op, props);
    }
    match name {
        "gimp:gegl-graph" => {
            let pipeline = args.iter().find_map(|(k, v)| match v {
                Value::String(s) if k == "string" => Some(s.clone()),
                _ => None,
            });
            done("gegl:gegl", vec![("string".into(), Prop::String(pipeline.unwrap_or_default()))])
        }
        "gimp:dilate" | "gimp:erode" => done("gegl:value-propagate", vec![("mode".into(), Prop::Enum((name == "gimp:erode") as i32))]),
        "gimp:gaussian-blur" => {
            let sigma = box_sigma(v("radius", 5.0));
            done("gegl:gaussian-blur", vec![float("std-dev-x", sigma), float("std-dev-y", sigma)])
        }
        "gimp:gaussian-blur-fir" => {
            let e = |k: &str, d: f64| (k.to_owned(), Prop::Enum(v(k, d) as i32));
            done("gegl:gaussian-blur", vec![float("std-dev-x", v("std-dev-x", 1.5)), float("std-dev-y", v("std-dev-y", 1.5)), e("filter", 0.0), e("abyss-policy", 1.0)])
        }
        "gimp:extract-component" => {
            let gegl = COMPONENTS.get(v("component", 0.0) as usize).copied().unwrap_or(0);
            done("gegl:component-extract", vec![("component".into(), Prop::Enum(gegl)), ("invert".into(), Prop::Bool(v("invert", 0.0) != 0.0)), ("linear".into(), Prop::Bool(v("linear", 0.0) != 0.0))])
        }
        "gimp:color-to-alpha" => {
            let c = [(v("red", 255.0) / 255.0) as f32, (v("green", 255.0) / 255.0) as f32, (v("blue", 255.0) / 255.0) as f32, 1.0];
            done("gegl:color-to-alpha", vec![("color".into(), Prop::Color(c)), float("transparency-threshold", v("transparency-threshold", 0.0)), float("opacity-threshold", v("opacity-threshold", 1.0))])
        }
        "gegl:color-exchange" => {
            let c = |p: &str, d: f64| ["red", "green", "blue"].map(|k| (v(&format!("{p}-{k}"), d) / 255.0) as f32);
            let c = |p: &str, d: f64| { let [r, g, b] = c(p, d); [r, g, b, 1.0] };
            let mut props = vec![("from-color".to_owned(), Prop::Color(c("from", 255.0))), ("to-color".to_owned(), Prop::Color(c("to", 0.0)))];
            props.extend(["red-threshold", "green-threshold", "blue-threshold"].map(|k| float(k, v(k, 0.0))));
            done("gegl:color-exchange", props)
        }
        "gimp:colorize" => done("gimp:colorize", vec![float("hue", v("hue", 180.0) / 360.0), float("saturation", v("saturation", 50.0) / 100.0), float("lightness", v("lightness", 0.0) / 100.0)]),
        "gimp:threshold" => done("gimp:threshold", vec![("channel".into(), Prop::Enum(v("channel", 0.0) as i32)), float("low", v("low", 127.0) / 255.0), float("high", v("high", 255.0) / 255.0)]),
        "gimp:brightness-contrast" => done("gimp:brightness-contrast", vec![config(format!("(brightness {})\n(contrast {})\n", v("brightness", 0.0) / 127.0, v("contrast", 0.0) / 127.0))]),
        "gimp:color-balance" => {
            let mut text = String::new();
            for range in BALANCE_RANGES {
                text += &format!("(range {range})\n");
                for axis in BALANCE_AXES {
                    text += &format!("({axis} {})\n", v(&format!("{axis}-{range}"), 0.0) / 100.0);
                }
            }
            text += &format!("(preserve-luminosity {})\n", yes(v("preserve-luminosity", 1.0)));
            done("gimp:color-balance", vec![config(text)])
        }
        "gimp:hue-saturation" => {
            let mut text = String::new();
            for (i, range) in HUE_RANGES.iter().enumerate() {
                let key = |k: &str| if i == 0 { k.to_owned() } else { format!("{k}-{i}") };
                text += &format!("(range {range})\n(hue {})\n(saturation {})\n(lightness {})\n", v(&key("hue"), 0.0) / 180.0, v(&key("saturation"), 0.0) / 100.0, v(&key("lightness"), 0.0) / 100.0);
            }
            text += &format!("(overlap {})\n", v("overlap", 0.0) / 100.0);
            done("gimp:hue-saturation", vec![config(text)])
        }
        "gimp:levels" => {
            let mut text = format!("(trc perceptual)\n(clamp-input {})\n(clamp-output {})\n", yes(v("clamp-input", 0.0)), yes(v("clamp-output", 0.0)));
            for (i, channel) in LEVEL_CHANNELS.iter().enumerate() {
                text += &format!("(channel {channel})\n");
                for (field, default, unit) in LEVEL_FIELDS {
                    let key = if i == 0 { field.to_owned() } else { format!("{field}-{i}") };
                    text += &format!("({field} {})\n", v(&key, default) / unit);
                }
            }
            done("gimp:levels", vec![("trc".into(), Prop::Enum(TRC_PERCEPTUAL)), config(text)])
        }
        "gimp:curves" => {
            let mut text = "(trc perceptual)\n".to_owned();
            let by_name: Args = args.iter().cloned().collect();
            for (key, _) in CURVE_CHANNELS {
                let points = curve_points(&by_name, key);
                let join = |v: Vec<String>| v.join(" ");
                let samples = curve_samples_typed(&points);
                text += &format!(
                    "(channel {key})\n(curve\n    (curve-type smooth)\n    (points {} {})\n    (point-types {} {})\n    (n-samples {})\n    (samples {} {}))\n",
                    points.len() * 2,
                    join(points.iter().map(|p| format!("{} {}", p.0, p.1)).collect()),
                    points.len(),
                    join(points.iter().map(|p| if p.2 { "corner" } else { "smooth" }.to_owned()).collect()),
                    samples.len(),
                    samples.len(),
                    join(samples.iter().map(f64::to_string).collect()),
                );
            }
            done("gimp:curves", vec![("trc".into(), Prop::Enum(TRC_PERCEPTUAL)), config(text)])
        }
        _ => {
            let props = args
                .iter()
                .filter_map(|(k, value)| {
                    let prop = match value {
                        Value::Bool(v) => Prop::Bool(*v),
                        Value::Int(v) => Prop::Int(*v as i32),
                        Value::Float(v) => Prop::Float(*v as f32),
                        Value::String(v) => Prop::String(v.clone()),
                        Value::Color(c) => Prop::Color([c.r, c.g, c.b, c.a]),
                        _ => return None,
                    };
                    Some((k.clone(), prop))
                })
                .collect();
            (name.to_owned(), "", props)
        }
    }
}

/// 設定文字拆成 `(名稱, 值們)`,依出現順序;巢狀的 `(curve …)` 內容一併攤平。
fn entries(config: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let spaced = config.replace('(', " ( ").replace(')', " ) ");
    let mut open = false;
    for token in spaced.split_whitespace() {
        match token {
            "(" => open = true,
            ")" => open = false,
            _ if open => {
                out.push((token.to_owned(), Vec::new()));
                open = false;
            }
            _ => {
                if let Some(last) = out.last_mut() {
                    last.1.push(token.to_owned());
                }
            }
        }
    }
    out
}

fn config_args(op: &str, config: &str) -> Args {
    let mut args = Args::new();
    let mut push = |k: String, v: f64| args.extend([(k, Value::Float(v))]);
    let mut section = 0usize;
    let mut points: Vec<(f64, f64, bool)> = Vec::new();
    for (name, values) in entries(config) {
        let word = values.first().map_or("", String::as_str);
        let num = || match word {
            "yes" => 1.0,
            "no" => 0.0,
            w => w.parse::<f64>().unwrap_or(0.0),
        };
        match (op, name.as_str()) {
            ("gimp:brightness-contrast", "brightness" | "contrast") => push(name.clone(), num() * 127.0),
            ("gimp:color-balance", "range") => section = BALANCE_RANGES.iter().position(|r| *r == word).unwrap_or(0),
            ("gimp:color-balance", "preserve-luminosity") => push(name.clone(), num()),
            ("gimp:color-balance", axis) if BALANCE_AXES.contains(&axis) => push(format!("{axis}-{}", BALANCE_RANGES[section]), num() * 100.0),
            ("gimp:hue-saturation", "range") => section = HUE_RANGES.iter().position(|r| *r == word).unwrap_or(0),
            ("gimp:hue-saturation", "overlap") => push(name.clone(), num() * 100.0),
            ("gimp:hue-saturation", "hue" | "saturation" | "lightness") => {
                let unit = if name == "hue" { 180.0 } else { 100.0 };
                push(if section == 0 { name.clone() } else { format!("{name}-{section}") }, num() * unit);
            }
            ("gimp:levels" | "gimp:curves", "channel") => section = LEVEL_CHANNELS.iter().position(|r| *r == word).unwrap_or(0),
            ("gimp:levels", "clamp-input" | "clamp-output") => push(name.clone(), num()),
            ("gimp:levels", field) => {
                if let Some(&(_, _, unit)) = LEVEL_FIELDS.iter().find(|f| f.0 == field) {
                    push(if section == 0 { name.clone() } else { format!("{name}-{section}") }, num() * unit);
                }
            }
            ("gimp:curves", "points") => {
                let v: Vec<f64> = values.iter().skip(1).filter_map(|w| w.parse().ok()).collect();
                points = v.chunks_exact(2).map(|p| (p[0], p[1], false)).collect();
            }
            ("gimp:curves", "point-types") => {
                let key = CURVE_CHANNELS[section].0;
                for (p, kind) in points.iter_mut().zip(values.iter().skip(1)) {
                    p.2 = kind == "corner";
                }
                push(format!("{key}-n"), points.len() as f64);
                for (i, p) in points.iter().enumerate() {
                    push(format!("{key}-x{i}"), p.0);
                    push(format!("{key}-y{i}"), p.1);
                    push(format!("{key}-c{i}"), p.2 as i32 as f64);
                }
            }
            _ => {}
        }
    }
    args
}

/// `to_gimp` 的反向:GIMP 的運算與屬性換回我們的程序與參數。
pub fn from_gimp(op: &str, props: &[(String, Prop)]) -> (String, Args) {
    let find = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, p)| p);
    let num = |k: &str| match find(k)? {
        Prop::Int(v) | Prop::Enum(v) => Some(*v as f64),
        Prop::Uint(v) => Some(*v as f64),
        Prop::Bool(v) => Some(*v as i32 as f64),
        Prop::Float(v) => Some(*v as f64),
        _ => None,
    };
    let color = |k: &str| match find(k)? {
        Prop::Color(c) => Some(*c),
        _ => None,
    };
    let pairs = |name: &str, list: Vec<(&str, f64)>| {
        let mut args = Args::new();
        args.extend(list.into_iter().map(|(k, v)| (k.to_owned(), Value::Float(v))));
        (name.to_owned(), args)
    };
    if let Some(Prop::Config(text)) = find("config") {
        return (op.to_owned(), config_args(op, text));
    }
    match op {
        "gegl:gegl" => {
            let mut args = Args::new();
            if let Some(Prop::String(s)) = find("string") {
                args.extend([("string".to_owned(), Value::String(s.clone()))]);
            }
            return ("gimp:gegl-graph".to_owned(), args);
        }
        "gegl:value-propagate" => return (if num("mode") == Some(1.0) { "gimp:erode" } else { "gimp:dilate" }.to_owned(), Args::new()),
        "gegl:gaussian-blur" => {
            let (x, y) = (num("std-dev-x").unwrap_or(1.5), num("std-dev-y").unwrap_or(1.5));
            // 正好是某個方框半徑的標準差、又沒有指定 FIR:是我們的 `gimp:gaussian-blur`。
            let r = ((-1.0 + (1.0 + 4.0 * x * x).sqrt()) / 2.0).round();
            if num("filter").is_none() && x == y && (box_sigma(r * 3.0) - x).abs() < 1e-4 {
                return pairs("gimp:gaussian-blur", vec![("radius", r * 3.0)]);
            }
            return pairs("gimp:gaussian-blur-fir", vec![("std-dev-x", x), ("std-dev-y", y), ("filter", num("filter").unwrap_or(0.0)), ("abyss-policy", num("abyss-policy").unwrap_or(1.0))]);
        }
        "gegl:color-to-alpha" => {
            let c = color("color").unwrap_or([1.0; 4]);
            return pairs("gimp:color-to-alpha", vec![("red", c[0] as f64 * 255.0), ("green", c[1] as f64 * 255.0), ("blue", c[2] as f64 * 255.0), ("transparency-threshold", num("transparency-threshold").unwrap_or(0.0)), ("opacity-threshold", num("opacity-threshold").unwrap_or(1.0))]);
        }
        "gegl:color-exchange" => {
            let (from, to) = (color("from-color").unwrap_or([1.0; 4]), color("to-color").unwrap_or([0.0, 0.0, 0.0, 1.0]));
            let mut list: Vec<(&str, f64)> = ["from-red", "from-green", "from-blue"].into_iter().zip(from.map(|v| v as f64 * 255.0)).collect();
            list.extend(["to-red", "to-green", "to-blue"].into_iter().zip(to.map(|v| v as f64 * 255.0)));
            list.extend(["red-threshold", "green-threshold", "blue-threshold"].map(|k| (k, num(k).unwrap_or(0.0))));
            return pairs("gegl:color-exchange", list);
        }
        "gegl:component-extract" => {
            // CMYK、LAB、LCH 分量我們沒有:落到第一項。
            let ours = COMPONENTS.iter().position(|&c| Some(c as f64) == num("component")).unwrap_or(0);
            return pairs("gimp:extract-component", vec![("component", ours as f64), ("invert", num("invert").unwrap_or(0.0)), ("linear", num("linear").unwrap_or(0.0))]);
        }
        "gimp:colorize" => return pairs("gimp:colorize", vec![("hue", num("hue").unwrap_or(0.5) * 360.0), ("saturation", num("saturation").unwrap_or(0.5) * 100.0), ("lightness", num("lightness").unwrap_or(0.0) * 100.0)]),
        "gimp:threshold" => return pairs("gimp:threshold", vec![("channel", num("channel").unwrap_or(0.0)), ("low", num("low").unwrap_or(0.5) * 255.0), ("high", num("high").unwrap_or(1.0) * 255.0)]),
        _ => {}
    }
    let same = SAME.iter().find(|(_, gimp, _)| *gimp == op);
    let mut args = Args::new();
    for (k, prop) in props {
        let k = if k == "background" && matches!(op, "gegl:pixelize" | "gegl:lens-distortion") { "bg-color" } else { k.as_str() };
        // 只留我們有的參數。
        if same.is_some_and(|(.., table)| !k.starts_with("color") && k != "value" && !k.ends_with("-color") && !table.iter().any(|(n, _)| *n == k)) {
            continue;
        }
        let value = match prop {
            Prop::Int(v) | Prop::Enum(v) => Value::Int(*v as i64),
            Prop::Uint(v) => Value::Int(*v as i64),
            Prop::Bool(v) => Value::Bool(*v),
            Prop::Float(v) => Value::Float(*v as f64),
            Prop::String(v) => Value::String(v.clone()),
            Prop::Color(c) => color_value(*c),
            Prop::Config(_) => continue,
        };
        args.extend([(k.to_owned(), value)]);
    }
    (same.map_or(op, |(ours, ..)| *ours).to_owned(), args)
}
