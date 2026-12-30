//! Option specs of the built-in tools, with GIMP's defaults.
//!
//! Sources (GPL-3.0-or-later):
//! - paint tools: `app/paint/gimppaintoptions.c` (`DEFAULT_BRUSH_SIZE` 20, `DEFAULT_BRUSH_SPACING` 0.1; size range
//!   1..`GIMP_BRUSH_MAX_SIZE` = 10000, spacing range 0.01..50).
//! - selection by region: `app/tools/gimpregionselectoptions.c` (`select-transparent` TRUE, `sample-merged` FALSE,
//!   `diagonal-neighbors` FALSE, `threshold` 0..255 default 15); `antialias` comes from the selection options (TRUE).
//!
//! Not aligned yet, on purpose: brush hardness / aspect ratio / angle / dynamics / jitter / fade (the engine brush
//! has no such parameters yet), the paint opacity and mode, and the wand's `select-criterion` (we only compare
//! composite colour). GIMP's "Smooth stroke" is off by default; our stabilizer defaults to `Smooth`, a decision taken
//! before this port (the user prefers it).

use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::command::{SelectCriterion, WandOptions};
use gimp_engine::Value;

use super::retouch_tool::Kind;
use gimp_engine::command::{CustomDynamics, Dynamics, Expand, Fade, FadeRepeat, InkSettings, InkShape, PaintMode};
use crate::tool::{OptionChoice, OptionScope, OptionWidget, ToolOptionSpec, ToolOptions};
use crate::StabilizerKind;

pub(super) fn spec(name: &str, label: &str, ty: ParamType, default: Value, range: Option<(f64, f64)>, widget: OptionWidget, group: &str) -> ToolOptionSpec {
    ToolOptionSpec {
        param: ParamSpec { name: name.into(), label: label.into(), ty, default: Some(default), range },
        group: group.into(),
        widget,
        scope: OptionScope::PerTool,
        when: vec![],
    }
}

/// Move: GIMP `gimpmoveoptions.c` `move-current`. GIMP's default is off (pick the layer under the pointer); here it is
/// on, so the layer selected in the layer list is the one that moves.
pub fn move_options() -> Vec<ToolOptionSpec> {
    // `move-type`: GIMP `gimpmoveoptions.c` (default layer). Alt switches to selection while
    // it is held at the press, as in `gimp_move_tool_modifier_key`.
    let choices = [("layer", "Layer"), ("selection", "Selection"), ("path", "Path")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    vec![
        spec("move-type", "Move", ParamType::String, Value::String("layer".into()), None, OptionWidget::Choice(choices), "Move"),
        // Only layers can be picked under the pointer; the selection and the path always are the active ones.
        shown_when(
            spec("move-current", "Move the active layer", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Move"),
            [("move-type", vec![Value::String("layer".into())])],
        ),
    ]
}

/// 顏色輸出啟用時,把目前漸層取樣交給引擎(`gimp_paint_options_get_gradient_color`)。
pub(super) fn color_ramp(dynamics: gimp_engine::command::Dynamics, env: &crate::tool::ToolEnv) -> Option<std::sync::Arc<[gimp_engine::Rgba]>> {
    match dynamics {
        gimp_engine::command::Dynamics::Custom(c) if c.inputs[gimp_engine::command::CustomDynamics::COLOR] != 0 => {
            // `gimp_paint_options_get_gradient_color`: the colour follows the dynamics value, reversed and blended as set
            // (GIMP stores `gradient-repeat` but does not use it here).
            let reverse = env.options.bool("gradient-reverse").unwrap_or(false);
            let space = match env.options.get("gradient-blend-color-space") {
                Some(Value::String(s)) if s == "linear" => gimp_engine::GradientBlendSpace::Linear,
                Some(Value::String(s)) if s == "cie-lab" => gimp_engine::GradientBlendSpace::CieLab,
                _ => gimp_engine::GradientBlendSpace::Perceptual,
            };
            env.gradient.map(|g| (0..256).map(|i| g.color_at_in(i as f64 / 255.0, reverse, env.fg, env.bg, space)).collect::<Vec<_>>().into())
        }
        _ => None,
    }
}

/// GIMP `gimptransformgridoptions.c` `clip` (Clipping, default Adjust).
pub fn resize_option() -> ToolOptionSpec {
    let choices = [("adjust", "Adjust"), ("clip", "Clip"), ("crop", "Crop to result"), ("crop-with-aspect", "Crop with aspect")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    spec("clip", "Clipping", ParamType::String, Value::String("adjust".into()), None, OptionWidget::Choice(choices), "Transform")
}

pub fn resize_of(options: &ToolOptions) -> gimp_engine::command::TransformResize {
    use gimp_engine::command::TransformResize as R;
    match options.get("clip") {
        Some(Value::String(s)) if s == "clip" => R::Clip,
        Some(Value::String(s)) if s == "crop" => R::Crop,
        Some(Value::String(s)) if s == "crop-with-aspect" => R::CropWithAspect,
        _ => R::Adjust,
    }
}

/// Rotate / Scale: GIMP `gimptransformoptions.c` `interpolation` (linear) and `gimptransformgridoptions.c`
/// `constrain-rotate` (off) / `constrain-scale` (on).
pub fn transform_options(rotate: bool) -> Vec<ToolOptionSpec> {
    let choices = [("none", "None"), ("linear", "Linear"), ("cubic", "Cubic"), ("nohalo", "NoHalo"), ("lohalo", "LoHalo")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    let label = if rotate { "15 degree steps" } else { "Keep aspect" };
    let default = Value::String("linear".into());
    let mut v = vec![
        spec("interpolation", "Interpolation", ParamType::String, default, None, OptionWidget::Choice(choices), "Transform"),
        spec("constrain", label, ParamType::Bool, Value::Bool(!rotate), None, OptionWidget::Checkbox, "Transform"),
        resize_option(),
    ];
    if !rotate {
        // GIMP `frompivot-scale` (off by default; here on: the opposite side moves the other way, the middle stays).
        v.push(spec("frompivot", "Around center", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Transform"));
    }
    v
}

/// 改了這些選項要重送一次即時預覽。
pub(super) const PREVIEW_OPTIONS: [&str; 4] = ["direction", "show-preview", "preview-opacity", "composited-preview"];

/// `gimptransformoptions.c` `direction` 與 `gimptransformgridoptions.c` 的影像預覽選項(預設:正向、顯示、不透明、
/// 不合成 = 預覽畫在整張影像上面)。
pub(super) fn preview_options() -> Vec<ToolOptionSpec> {
    let directions = [("forward", "Normal (Forward)"), ("backward", "Corrective (Backward)")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    let shown = [("show-preview", vec![Value::Bool(true)])];
    let own = [("show-preview", vec![Value::Bool(true)]), ("composited-preview", vec![Value::Bool(false)])];
    vec![
        spec("direction", "Direction", ParamType::String, Value::String("forward".into()), None, OptionWidget::Choice(directions), "Transform"),
        // `gimptransformgridoptions.c` `grid-type`(這裡沿用矩形工具的那一組)。
        spec("guide", "Guides", ParamType::String, Value::String("none".into()), None, OptionWidget::Choice(guide_choices()), "Transform"),
        spec("show-preview", "Show image preview", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Transform"),
        shown_when(spec("preview-opacity", "Image opacity", ParamType::Float, Value::Float(100.0), Some((0.0, 100.0)), OptionWidget::Slider, "Transform"), own),
        shown_when(spec("composited-preview", "Composited preview", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Transform"), shown),
    ]
}

/// GIMP `gimptransformoptions.c` `type`(*Transform:*):圖層、選取、路徑或整張影像。
pub(super) fn target_option() -> ToolOptionSpec {
    let choices = [("layer", "Layer"), ("selection", "Selection"), ("path", "Path"), ("image", "Image")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    spec("transform-type", "Transform", ParamType::String, Value::String("layer".into()), None, OptionWidget::Choice(choices), "Transform")
}

/// Flip: GIMP `gimpflipoptions.c` `flip-type`, default horizontal.
pub fn flip_options() -> Vec<ToolOptionSpec> {
    let choices = [("horizontal", "Horizontal"), ("vertical", "Vertical")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    let default = Value::String("horizontal".into());
    vec![target_option(), spec("flip-type", "Direction", ParamType::String, default, None, OptionWidget::Choice(choices), "Flip"), resize_option()]
}

/// Bucket fill: GIMP `gimpbucketfilloptions.c` (fill foreground, similar colours, threshold 15, antialiasing and
/// transparent areas on, sample merged and diagonal neighbours off). Opacity is in percent for the option bar.
pub fn bucket_fill_options() -> Vec<ToolOptionSpec> {
    let choice = |values: &[(&str, &str)]| {
        let choices = values.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() });
        OptionWidget::Choice(choices.collect())
    };
    let text = |v: &str| Value::String(v.into());
    let mut v = vec![
        mode_option(),
        spec("fill-mode", "Fill", ParamType::String, text("fg"), None, choice(&[("fg", "FG color"), ("bg", "BG color"), ("pattern", "Pattern")]), "Fill"),
        spec("fill-area", "Area", ParamType::String, text("similar"), None, choice(&[("similar", "Similar colors"), ("selection", "Selection"), ("line-art", "Line art")]), "Fill"),
        spec("opacity", "Opacity", ParamType::Float, Value::Float(100.0), Some((0.0, 100.0)), OptionWidget::Slider, "Fill"),
    ];
    v.extend(region_options());
    v.push(spec("diagonal", "Diagonal neighbors", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Region"));
    // Colour similarity has no part in line art fill.
    let similar = ["threshold", "select-criterion", "sample_merged", "diagonal", "feather", "feather-radius"];
    for spec in v.iter_mut().filter(|s| similar.contains(&s.param.name.as_str())) {
        spec.when.push(("fill-area".into(), vec![text("similar"), text("selection")]));
    }
    // `gimpbucketfilloptions.c`.
    let line = |s| shown_when(s, [("fill-area", vec![text("line-art")])]);
    v.push(line(spec("line-art-source", "Source", ParamType::String, text("sample-merged"), None, choice(&[("sample-merged", "All visible layers"), ("active-layer", "Selected layer"), ("lower-layer", "Layer below"), ("upper-layer", "Layer above")]), "Line art")));
    v.push(line(spec("line-art-threshold", "Line art detection threshold", ParamType::Float, Value::Float(0.92), Some((0.0, 1.0)), OptionWidget::Slider, "Line art")));
    v.push(line(spec("line-art-max-grow", "Maximum growing size", ParamType::Float, Value::Float(3.0), Some((1.0, 100.0)), OptionWidget::Slider, "Line art")));
    v.push(line(spec("line-art-closure", "Automatic closure", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Line art")));
    v.push(line(spec("line-art-max-gap", "Maximum gap length", ParamType::Float, Value::Float(100.0), Some((0.0, 1000.0)), OptionWidget::Slider, "Line art")));
    v.push(line(spec("line-art-feather", "Feather edges", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Line art")));
    v.push(shown_when(spec("line-art-feather-radius", "Radius", ParamType::Float, Value::Float(10.0), Some((0.0, 100.0)), OptionWidget::Slider, "Line art"), [("fill-area", vec![text("line-art")]), ("line-art-feather", vec![Value::Bool(true)])]));
    // GIMP's default stroke tool is the pencil; choosing another tool is not offered.
    v.push(line(spec("line-art-stroke-border", "Stroke borders", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Line art")));
    v.push(shown_when(spec("line-art-stroke-tool", "Stroke tool", ParamType::String, text("pencil"), None, choice(&[("pencil", "Pencil"), ("paintbrush", "Paintbrush")]), "Line art"), [("fill-area", vec![text("line-art")]), ("line-art-stroke-border", vec![Value::Bool(true)])]));
    v.push(line(spec("fill-color-as-line-art", "Manual closure in fill layer", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Line art")));
    v.push(shown_when(spec("fill-color-as-line-art-threshold", "Threshold", ParamType::Float, Value::Float(15.0), Some((0.0, 255.0)), OptionWidget::Slider, "Line art"), [("fill-area", vec![text("line-art")]), ("fill-color-as-line-art", vec![Value::Bool(true)])]));
    v
}

/// Gradient: GIMP `gimpgradientoptions.c` (shape linear, repeat none, offset 0..100 default 0, reverse off). Opacity is in
/// percent. GIMP's Shapeburst shapes, dither and supersampling are not offered.
pub fn gradient_options() -> Vec<ToolOptionSpec> {
    let choice = |values: &[(&str, &str)]| {
        let choices = values.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() });
        OptionWidget::Choice(choices.collect())
    };
    let text = |v: &str| Value::String(v.into());
    let shapes = [
        ("linear", "Linear"),
        ("bilinear", "Bi-linear"),
        ("radial", "Radial"),
        ("square", "Square"),
        ("conical-symmetric", "Conical (sym)"),
        ("conical-asymmetric", "Conical (asym)"),
        ("spiral-clockwise", "Spiral (cw)"),
        ("spiral-anticlockwise", "Spiral (ccw)"),
        ("shapeburst-angular", "Shaped (angular)"),
        ("shapeburst-spherical", "Shaped (spherical)"),
        ("shapeburst-dimpled", "Shaped (dimpled)"),
    ];
    let repeats = [("none", "None"), ("sawtooth", "Sawtooth wave"), ("triangular", "Triangular wave"), ("truncate", "Truncate")];
    vec![
        mode_option(),
        spec("shape", "Shape", ParamType::String, text("linear"), None, choice(&shapes), "Gradient"),
        shown_when(spec("distance-metric", "Distance metric", ParamType::String, text("euclidean"), None, choice(&[("euclidean", "Euclidean"), ("manhattan", "Manhattan"), ("chebyshev", "Chebyshev")]), "Gradient"), [("shape", vec![text("shapeburst-angular"), text("shapeburst-spherical"), text("shapeburst-dimpled")])]),
        spec("repeat", "Repeat", ParamType::String, text("none"), None, choice(&repeats), "Gradient"),
        spec("blend-color-space", "Blend color space", ParamType::String, text("perceptual"), None, choice(&[("perceptual", "Perceptual RGB"), ("linear", "Linear RGB"), ("cie-lab", "CIE Lab")]), "Gradient"),
        spec("reverse", "Reverse", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Gradient"),
        spec("offset", "Offset", ParamType::Float, Value::Float(0.0), Some((0.0, 100.0)), OptionWidget::Slider, "Gradient"),
        spec("dither", "Dithering", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Gradient"),
        // `gimpgradientoptions.c` `instant`、`modify-active`,預設都關。
        spec("instant", "Instant mode", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Gradient"),
        spec("modify-active", "Modify active gradient", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Gradient"),
        spec("supersample", "Adaptive supersampling", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Gradient"),
        shown_when(spec("supersample-depth", "Max depth", ParamType::Float, Value::Float(3.0), Some((1.0, 9.0)), OptionWidget::Slider, "Gradient"), [("supersample", vec![Value::Bool(true)])]),
        shown_when(spec("supersample-threshold", "Threshold", ParamType::Float, Value::Float(0.2), Some((0.0, 4.0)), OptionWidget::Slider, "Gradient"), [("supersample", vec![Value::Bool(true)])]),
        spec("opacity", "Opacity", ParamType::Float, Value::Float(100.0), Some((0.0, 100.0)), OptionWidget::Slider, "Gradient"),
    ]
}

/// Paths: GIMP `gimppathoptions.c` / `gimptoolpath.c`: `path-edit-mode` (Design by default) and `path-polygonal` (off).
pub fn path_options() -> Vec<ToolOptionSpec> {
    let modes = [("design", "Design"), ("edit", "Edit"), ("move", "Move")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    vec![
        spec("path-mode", "Edit mode", ParamType::String, Value::String("design".into()), None, OptionWidget::Choice(modes), "Paths"),
        spec("polygonal", "Polygonal", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Paths"),
        // `gimppathoptions.c` `path-auto-connect`(預設開)。
        spec("path-auto-connect", "Auto-connect on click", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Paths"),
        // What "Vector layer" draws (`gimpvectorlayeroptions.c`: fill with the background, 6 px stroke with the foreground).
        spec("vector-fill", "Fill", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Vector layer"),
        spec("vector-stroke", "Stroke", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Vector layer"),
        shown_when(
            spec("vector-width", "Line width", ParamType::Float, Value::Float(6.0), Some((0.0, 200.0)), OptionWidget::Slider, "Vector layer"),
            [("vector-stroke", vec![Value::Bool(true)])],
        ),
    ]
}

/// Text: GIMP `gimptext.c` defaults (size 24 px 0..8192, antialias on, left justified, line and letter spacing 0).
pub fn text_options() -> Vec<ToolOptionSpec> {
    let choices = [("left", "Left"), ("right", "Right"), ("center", "Centered")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    let choice = |items: &[(&str, &str)]| -> OptionWidget {
        OptionWidget::Choice(items.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect())
    };
    vec![
        spec("font-size", "Font size", ParamType::Float, Value::Float(24.0), Some((1.0, 1000.0)), OptionWidget::Slider, "Text"),
        // `gimptextoptions.c` `font-size-unit` / `outline-width-unit`:只改欄位用的單位,存的值一律是像素。
        spec("font-size-unit", "Size unit", ParamType::String, Value::String("px".into()), None, choice(&[("px", "px"), ("pt", "pt"), ("mm", "mm"), ("in", "in")]), "Text"),
        spec(
            "base-direction",
            "Direction",
            ParamType::String,
            Value::String("ltr".into()),
            None,
            choice(&[("ltr", "Horizontal"), ("ttb-rtl", "Vertical, right to left"), ("ttb-rtl-upright", "Vertical, right to left, upright"), ("ttb-ltr", "Vertical, left to right"), ("ttb-ltr-upright", "Vertical, left to right, upright")]),
            "Text",
        ),
        spec("justify", "Justify", ParamType::String, Value::String("left".into()), None, OptionWidget::Choice(choices), "Text"),
        spec("antialias", "Antialiasing", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Text"),
        spec("line-spacing", "Line spacing", ParamType::Float, Value::Float(0.0), Some((-100.0, 100.0)), OptionWidget::Slider, "Text"),
        spec("letter-spacing", "Letter spacing", ParamType::Float, Value::Float(0.0), Some((-100.0, 100.0)), OptionWidget::Slider, "Text"),
        spec("indent", "Indentation", ParamType::Float, Value::Float(0.0), Some((-200.0, 200.0)), OptionWidget::Slider, "Text"),
        spec(
            "hinting",
            "Hinting",
            ParamType::String,
            Value::String("medium".into()),
            None,
            choice(&gimp_engine::TextHinting::ALL.map(|h| (h.1, h.2))),
            "Text",
        ),
        spec("language", "Language", ParamType::String, Value::String(String::new()), None, OptionWidget::Text, "Text"),
        spec("box-mode", "Box", ParamType::String, Value::String("dynamic".into()), None, choice(&[("dynamic", "Dynamic"), ("fixed", "Fixed")]), "Text"),
        // Not a GIMP option: the space between the box and the text (not kept in XCF).
        spec("padding", "Padding", ParamType::Float, Value::Float(0.0), Some((0.0, 200.0)), OptionWidget::Slider, "Text"),
        // `gimptextoptions.c`: outline (GimpTextOutline), outline-width (default 4), outline-direction, outline-join-style.
        spec("outline", "Outline", ParamType::String, Value::String("none".into()), None, choice(&[("none", "Filled"), ("stroke-only", "Outlined"), ("stroke-fill", "Outlined and filled")]), "Outline"),
        spec("outline-width", "Width", ParamType::Float, Value::Float(4.0), Some((0.0, 100.0)), OptionWidget::Slider, "Outline"),
        spec("outline-width-unit", "Width unit", ParamType::String, Value::String("px".into()), None, choice(&[("px", "px"), ("pt", "pt"), ("mm", "mm"), ("in", "in")]), "Outline"),
        spec("outline-direction", "Direction", ParamType::String, Value::String("outer".into()), None, choice(&[("outer", "Outer"), ("inner", "Inner"), ("centered", "Centered")]), "Outline"),
        spec("outline-join-style", "Join style", ParamType::String, Value::String("miter".into()), None, choice(&[("miter", "Miter"), ("round", "Round"), ("bevel", "Bevel")]), "Outline"),
        spec("outline-color", "Color", ParamType::Color, Value::Color(gimp_engine::TextOutline::default().color), None, OptionWidget::ColorPicker, "Outline"),
        spec("outline-miter-limit", "Miter limit", ParamType::Float, Value::Float(2.0), Some((0.0, 100.0)), OptionWidget::Slider, "Outline"),
        spec("outline-antialias", "Antialiasing", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Outline"),
        spec("outline-cap-style", "Cap style", ParamType::String, Value::String("butt".into()), None, choice(&[("butt", "Butt"), ("round", "Round"), ("square", "Square")]), "Outline"),
        spec(
            "outline-dash-preset",
            "Dash preset",
            ParamType::String,
            Value::String("line".into()),
            None,
            choice(&[("line", "Line"), ("long-dash", "Long dashes"), ("medium-dash", "Medium dashes"), ("short-dash", "Short dashes"), ("sparse-dots", "Sparse dots"), ("normal-dots", "Normal dots"), ("dense-dots", "Dense dots"), ("stipples", "Stipples"), ("dash-dot", "Dash, dot"), ("dash-dot-dot", "Dash, dot, dot"), ("custom", "Custom")]),
            "Outline",
        ),
        shown_when(spec("outline-dash-pattern", "Dash pattern", ParamType::String, Value::String("7 2 1 2".into()), None, OptionWidget::Text, "Outline"), [("outline-dash-preset", vec![Value::String("custom".into())])]),
        spec("outline-dash-offset", "Dash offset", ParamType::Float, Value::Float(0.0), Some((0.0, 20.0)), OptionWidget::Slider, "Outline"),
    ]
}

/// The paint modes: Normal, Behind and every blend mode, with the value kept in the option (the label, lower case).
fn paint_modes() -> impl Iterator<Item = (String, &'static str, PaintMode)> {
    let id = |label: &str| label.to_ascii_lowercase().replace(' ', "-");
    // GIMP 的順序:Normal、Dissolve、Behind、Color erase…
    let blend = |&(m, label): &(gimp_engine::BlendMode, &'static str)| (label, PaintMode::Blend(m));
    [("Normal", PaintMode::Normal)]
        .into_iter()
        .chain(gimp_engine::BlendMode::LIST[1..2].iter().map(blend))
        .chain([("Behind", PaintMode::Behind)])
        .chain(gimp_engine::BlendMode::LIST[2..].iter().map(blend))
        .map(move |(label, mode)| (id(label), label, mode))
}

/// GIMP's `paint-mode`.
fn mode_option() -> ToolOptionSpec {
    let choices = paint_modes().map(|(v, l, _)| OptionChoice { value: Value::String(v), label: l.into() }).collect();
    spec("mode", "Mode", ParamType::String, Value::String("normal".into()), None, OptionWidget::Choice(choices), "Mode")
}

/// The paint mode the options say; Normal without the option.
pub fn paint_mode(options: &ToolOptions) -> PaintMode {
    let name = match options.get("mode") {
        Some(Value::String(s)) => s.as_str(),
        _ => "normal",
    };
    paint_modes().find(|m| m.0 == name).map_or(PaintMode::Normal, |m| m.2)
}

static DYNAMICS: [(&str, &str, Dynamics); 8] = [
    ("off", "Off", Dynamics::Off),
    ("pressure-size", "Pressure Size", Dynamics::PressureSize),
    ("pressure-opacity", "Pressure Opacity", Dynamics::PressureOpacity),
    ("basic", "Basic Dynamics", Dynamics::Basic),
    ("velocity-tapering", "Velocity Tapering", Dynamics::VelocityTapering),
    ("fade-tapering", "Fade Tapering", Dynamics::FadeTapering),
    ("tilt-angle", "Tilt Angle", Dynamics::TiltAngle),
    ("track-direction", "Track Direction", Dynamics::TrackDirection),
];

/// GIMP's dynamics resource, as the built-in sets (`GIMP_DEFAULT_DYNAMICS` "Pressure Size").
fn dynamics_option() -> ToolOptionSpec {
    let choices = DYNAMICS.iter().map(|(v, l, _)| (*v, *l)).chain([("custom", "Custom")]).map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() }).collect();
    spec("dynamics", "Dynamics", ParamType::String, Value::String("pressure-size".into()), None, OptionWidget::Choice(choices), "Dynamics")
}

/// The dynamics editor for "Custom": which inputs drive the output being edited, and each pair's response curve
/// (control points in percent, `CurveEditor::to_text`). The order is that of `CustomDynamics`.
const CUSTOM_OUTPUTS: [(&str, &str); CustomDynamics::OUTPUTS] = [("size", "Size"), ("opacity", "Opacity"), ("angle", "Angle"), ("hardness", "Hardness"), ("aspect", "Aspect ratio"), ("spacing", "Spacing"), ("flow", "Flow"), ("rate", "Rate"), ("color", "Color"), ("force", "Force"), ("jitter", "Jitter")];
const CUSTOM_INPUTS: [(&str, &str, u8); CustomDynamics::INPUTS] = [
    ("pressure", "Pressure", CustomDynamics::PRESSURE),
    ("velocity", "Velocity", CustomDynamics::VELOCITY),
    ("direction", "Direction", CustomDynamics::DIRECTION),
    ("tilt", "Tilt", CustomDynamics::TILT),
    ("fade", "Fade", CustomDynamics::FADE),
    ("random", "Random", CustomDynamics::RANDOM),
];
const LINEAR_CURVE: &str = "0,0 100,100";

fn custom_dynamics_options() -> Vec<ToolOptionSpec> {
    let custom = ("dynamics", vec![Value::String("custom".into())]);
    let choices = CUSTOM_OUTPUTS.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect();
    let mut out = vec![shown_when(
        spec("dynamics-output", "Dynamics output", ParamType::String, Value::String("size".into()), None, OptionWidget::Choice(choices), "Dynamics"),
        [custom.clone()],
    )];
    // Colour taken from the gradient by the Color output.
    let space = [("perceptual", "Perceptual RGB"), ("linear", "Linear RGB"), ("cie-lab", "CIE Lab")].into_iter().map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() }).collect();
    out.push(shown_when(spec("gradient-reverse", "Reverse gradient", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Dynamics"), [custom.clone()]));
    out.push(shown_when(spec("gradient-blend-color-space", "Blend color space", ParamType::String, Value::String("perceptual".into()), None, OptionWidget::Choice(space), "Dynamics"), [custom.clone()]));
    for (o, _) in CUSTOM_OUTPUTS {
        let edited = ("dynamics-output", vec![Value::String(o.into())]);
        for (i, input, _) in CUSTOM_INPUTS {
            // "Pressure Size", the default: pressure drives the size.
            let on = o == "size" && i == "pressure";
            out.push(shown_when(
                spec(&format!("dynamics-{o}-{i}"), input, ParamType::Bool, Value::Bool(on), None, OptionWidget::Checkbox, "Dynamics"),
                [custom.clone(), edited.clone()],
            ));
            out.push(shown_when(
                spec(&format!("dynamics-{o}-{i}-curve"), &format!("{input} curve"), ParamType::String, Value::String(LINEAR_CURVE.into()), None, OptionWidget::Text, "Dynamics"),
                [custom.clone(), edited.clone(), (&format!("dynamics-{o}-{i}"), vec![Value::Bool(true)])],
            ));
        }
    }
    out
}

/// The curve the text describes, sampled for the engine (`gimp_curve_calculate`).
fn parse_curve(text: &str) -> [u8; CustomDynamics::SAMPLES] {
    let samples = crate::curve_editor::CurveEditor::from_text(text).samples();
    let last = (samples.len() - 1) as f64 / (CustomDynamics::SAMPLES - 1) as f64;
    std::array::from_fn(|i| {
        let t = i as f64 * last;
        let (low, f) = (t.floor() as usize, t.fract());
        let high = (low + 1).min(samples.len() - 1);
        ((samples[low] * (1.0 - f) + samples[high] * f) * 255.0).round() as u8
    })
}

pub fn dynamics(options: &ToolOptions) -> Dynamics {
    // `dynamics-enabled`(預設開):關掉時不套任何動態,選的那組保留。
    if options.bool("dynamics-enabled") == Some(false) {
        return Dynamics::Off;
    }
    let name = match options.get("dynamics") {
        Some(Value::String(s)) => s.as_str(),
        _ => "pressure-size",
    };
    if name == "custom" {
        let mut c = CustomDynamics::default();
        for (o, (output, _)) in CUSTOM_OUTPUTS.iter().enumerate() {
            for (i, (input, _, bit)) in CUSTOM_INPUTS.iter().enumerate() {
                if options.bool(&format!("dynamics-{output}-{input}")).unwrap_or(false) {
                    c.inputs[o] |= bit;
                    if let Some(Value::String(text)) = options.get(&format!("dynamics-{output}-{input}-curve")) {
                        c.curves[o][i] = parse_curve(text);
                    }
                }
            }
        }
        return Dynamics::Custom(c);
    }
    DYNAMICS.iter().find(|d| d.0 == name).map_or_else(Dynamics::default, |d| d.2)
}

pub fn paint_options() -> Vec<ToolOptionSpec> {
    let choices = StabilizerKind::ALL
        .iter()
        .map(|k| OptionChoice { value: Value::String(stabilizer_name(*k).into()), label: k.label().into() })
        .collect();
    let mut v = vec![
        mode_option(),
        spec("dynamics-enabled", "Enable dynamics", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Dynamics"),
        dynamics_option(),
        // GIMP `gimpcontext.c`: opacity 0..1, default 1.
        spec("opacity", "Opacity", ParamType::Float, Value::Float(1.0), Some((0.0, 1.0)), OptionWidget::Slider, "Brush"),
        // GIMP 的硬度取自筆刷本身;預設筆刷是 "2. Hardness 050"(`gimpcoreconfig.c`)。
        spec("hardness", "Hardness", ParamType::Float, Value::Float(0.5), Some((0.0, 1.0)), OptionWidget::Slider, "Brush"),
        // GIMP `application-mode`,預設 constant。
        spec("incremental", "Incremental", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Brush"),
        // GIMP `brush-lock-to-view`,預設關閉。
        spec("lock-to-view", "Lock brush to view", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Brush"),
        spec("size", "Size", ParamType::Float, Value::Float(20.0), Some((1.0, 10_000.0)), OptionWidget::Slider, "Brush"),
        spec("spacing", "Spacing", ParamType::Float, Value::Float(0.1), Some((0.01, 50.0)), OptionWidget::Slider, "Brush"),
        // The brush's name: "round" is the generated default brush, the others come from the engine's brush library
        // (the choices are not fixed, so this is a picker, not a choice list).
        spec("brush", "Brush", ParamType::String, Value::String("round".into()), None, OptionWidget::ResourcePicker, "Brush"),
        // GIMP `gimppaintoptions.c`: brush-aspect-ratio -20..20 default 0, brush-angle -180..180 default 0.
        spec("aspect-ratio", "Aspect ratio", ParamType::Float, Value::Float(0.0), Some((-20.0, 20.0)), OptionWidget::Slider, "Brush"),
        spec("angle", "Angle", ParamType::Float, Value::Float(0.0), Some((-180.0, 180.0)), OptionWidget::Slider, "Brush"),
        // Read when the stroke starts: changing it mid-stroke must not swap the filter under the pen.
        ToolOptionSpec {
            scope: OptionScope::Snapshot,
            when: vec![],
            ..spec(
                "stabilizer",
                "Stabilizer",
                ParamType::String,
                Value::String(stabilizer_name(StabilizerKind::default()).into()),
                None,
                OptionWidget::Choice(choices),
                "Stroke",
            )
        },
    ];
    // Right after the "Dynamics" choice.
    v.splice(3..3, custom_dynamics_options());
    v.extend(fade_options());
    // `brush-link-*`(預設開):連結的值在換筆刷時取筆刷的原生值。
    for (name, label) in LINKED {
        v.push(spec(&format!("link-{name}"), &format!("Link {label} to brush"), ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Brush links"));
    }
    v
}

/// 可以連結到筆刷原生值的選項(選項名稱、顯示名稱)。
pub const LINKED: [(&str, &str); 5] = [("size", "size"), ("aspect-ratio", "aspect ratio"), ("angle", "angle"), ("spacing", "spacing"), ("hardness", "hardness")];

/// `gimppaintoptions.c`:fade-length 0..32767(預設 100,像素)、fade-reverse、fade-repeat。
fn fade_options() -> Vec<ToolOptionSpec> {
    let repeats = [("none", "None (extend)"), ("sawtooth", "Sawtooth wave"), ("triangular", "Triangular wave"), ("truncate", "Truncate")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    vec![
        spec("fade-length", "Fade length", ParamType::Float, Value::Float(100.0), Some((0.0, 32767.0)), OptionWidget::Slider, "Dynamics"),
        spec("fade-repeat", "Repeat", ParamType::String, Value::String("none".into()), None, OptionWidget::Choice(repeats), "Dynamics"),
        spec("fade-reverse", "Reverse fade", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Dynamics"),
    ]
}

pub fn fade(options: &ToolOptions) -> Fade {
    let repeat = match options.get("fade-repeat") {
        Some(Value::String(s)) if s == "sawtooth" => FadeRepeat::Sawtooth,
        Some(Value::String(s)) if s == "triangular" => FadeRepeat::Triangular,
        Some(Value::String(s)) if s == "truncate" => FadeRepeat::Truncate,
        _ => FadeRepeat::None,
    };
    Fade { length: options.float("fade-length").unwrap_or(100.0) as f32, reverse: options.bool("fade-reverse").unwrap_or(false), repeat }
}

/// `hard`(Hard edge):橡皮擦、仿製、修復、模糊 / 銳利化、加深 / 加亮、塗抹才有(`gimppaintoptions-gui.c`)。
fn hard_option() -> ToolOptionSpec {
    // 「Brush」組的選項由前端另外排版,一般清單不列;硬邊放在「Edge」。
    spec("hard", "Hard edge", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Edge")
}

/// Expand layers(`expand-use`、`expand-amount` 1..1000 預設 100、`expand-mask-fill-type` 預設白)。
/// GIMP 仿製、修復、塗抹、模糊也有;這裡只做筆刷、鉛筆與噴槍。
pub fn expand_options() -> Vec<ToolOptionSpec> {
    let used = || ("expand-use", vec![Value::Bool(true)]);
    let fills = [("white", "White"), ("black", "Black")].into_iter().map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() }).collect();
    vec![
        spec("expand-use", "Expand layers", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Expand"),
        shown_when(spec("expand-amount", "Expand amount", ParamType::Float, Value::Float(100.0), Some((1.0, 1000.0)), OptionWidget::Slider, "Expand"), [used()]),
        shown_when(spec("expand-mask-fill", "Fill layer mask with", ParamType::String, Value::String("white".into()), None, OptionWidget::Choice(fills), "Expand"), [used()]),
    ]
}

pub fn expand(options: &ToolOptions) -> Option<Expand> {
    (options.bool("expand-use") == Some(true)).then(|| Expand {
        amount: options.float("expand-amount").unwrap_or(100.0).round() as u32,
        mask_white: !matches!(options.get("expand-mask-fill"), Some(Value::String(s)) if s == "black"),
    })
}

/// GIMP's jitter and force (`gimppaintoptions.c`: `use-jitter` off, `jitter-amount` 0.2 in 0..50,
/// `brush-force` 0.5 in 0..1). Every brush tool has them; the pencil has no force (`gimppaintoptions-gui.c`).
pub fn jitter_force_options() -> Vec<ToolOptionSpec> {
    let use_jitter = ("use-jitter", vec![Value::Bool(true)]);
    vec![
        spec("force", "Force", ParamType::Float, Value::Float(0.5), Some((0.0, 1.0)), OptionWidget::Slider, "Dynamics"),
        spec("use-jitter", "Apply jitter", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Dynamics"),
        shown_when(spec("jitter-amount", "Jitter amount", ParamType::Float, Value::Float(0.2), Some((0.0, 50.0)), OptionWidget::Slider, "Dynamics"), [use_jitter]),
    ]
}

/// (jitter amount, force) as `BrushSettings` wants them.
pub fn jitter_force(options: &ToolOptions) -> (f32, f32) {
    let use_jitter = matches!(options.get("use-jitter"), Some(Value::Bool(true)));
    let jitter = if use_jitter { options.float("jitter-amount").unwrap_or(0.2) as f32 } else { 0.0 };
    (jitter, options.float("force").unwrap_or(0.5) as f32)
}

/// The brush tools (paintbrush, pencil, eraser, airbrush): the paint options plus jitter and force.
pub fn brush_tool_options() -> Vec<ToolOptionSpec> {
    let mut v = paint_options();
    v.extend(jitter_force_options());
    v
}

/// Clone and Heal: the paintbrush's shape options plus GIMP's source options (`gimpsourceoptions.c`).
/// `pattern`: Clone (not Heal) has `clone-type` (`gimpcloneoptions.c`).
pub fn clone_options(pattern: bool) -> Vec<ToolOptionSpec> {
    let mut specs = paint_options();
    specs.retain(|s| !matches!(s.param.name.as_str(), "incremental" | "stabilizer"));
    specs.extend(jitter_force_options());
    specs.push(hard_option());
    let choices = [("none", "None"), ("aligned", "Aligned"), ("registered", "Registered"), ("fixed", "Fixed")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    if !pattern {
        specs.retain(|s| s.param.name != "mode");
    }
    if pattern {
        let types = [("image", "Image"), ("pattern", "Pattern")].into_iter().map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() }).collect();
        specs.push(spec("clone-type", "Source", ParamType::String, Value::String("image".into()), None, OptionWidget::Choice(types), "Source"));
    }
    specs.push(spec("align-mode", "Alignment", ParamType::String, Value::String("none".into()), None, OptionWidget::Choice(choices), "Source"));
    specs.push(spec("sample-merged", "Sample merged", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Source"));
    specs
}

/// Smudge, Blur / Sharpen and Dodge / Burn: the brush's shape options plus each tool's own (`gimpsmudgeoptions.c`,
/// `gimpconvolveoptions.c`, `gimpdodgeburnoptions.c`). Only Dodge / Burn has `incremental` (`gimppaintoptions-gui.c`).
pub fn retouch_options(kind: Kind) -> Vec<ToolOptionSpec> {
    let mut specs = paint_options();
    specs.retain(|s| !matches!(s.param.name.as_str(), "incremental" | "stabilizer" | "mode"));
    specs.extend(jitter_force_options());
    let choice = |values: &[(&str, &str)]| {
        OptionWidget::Choice(values.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect())
    };
    let text = |v: &str| Value::String(v.into());
    let percent = |name: &str, label: &str, default: f64| spec(name, label, ParamType::Float, Value::Float(default), Some((0.0, 100.0)), OptionWidget::Slider, "Retouch");
    let check = |name: &str, label: &str| spec(name, label, ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Retouch");
    match kind {
        Kind::Smudge => specs.extend([check("no-erasing", "No erasing effect"), check("sample-merged", "Sample merged"), percent("rate", "Rate", 50.0), percent("flow", "Flow", 0.0)]),
        Kind::Convolve => specs.extend([
            spec("type", "Convolve type", ParamType::String, text("blur"), None, choice(&[("blur", "Blur"), ("sharpen", "Sharpen")]), "Retouch"),
            percent("rate", "Rate", 50.0),
        ]),
        Kind::DodgeBurn => specs.extend([
            spec("type", "Type", ParamType::String, text("dodge"), None, choice(&[("dodge", "Dodge"), ("burn", "Burn")]), "Retouch"),
            spec("range", "Range", ParamType::String, text("midtones"), None, choice(&[("shadows", "Shadows"), ("midtones", "Midtones"), ("highlights", "Highlights")]), "Retouch"),
            percent("exposure", "Exposure", 50.0),
            check("incremental", "Incremental"),
        ]),
    }
    specs
}

/// Align: `gimpalignoptions.c`. The anchor (`pivot-x`, `pivot-y`) is one of three points per axis.
pub fn align_options() -> Vec<ToolOptionSpec> {
    let choice = |name: &str, label: &str, default: &str, values: &[(&str, &str)]| {
        let choices = values.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect();
        spec(name, label, ParamType::String, Value::String(default.into()), None, OptionWidget::Choice(choices), "Align")
    };
    vec![
        choice("relative-to", "Relative to", "image", &[("image", "Image"), ("selection", "Selection"), ("picked", "Picked object")]),
        choice("anchor-x", "Anchor across", "middle", &[("start", "Left edge"), ("middle", "Center"), ("end", "Right edge")]),
        choice("anchor-y", "Anchor down", "middle", &[("start", "Top edge"), ("middle", "Middle"), ("end", "Bottom edge")]),
        spec("align-contents", "Use extents of layer contents", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Align"),
    ]
}

/// Eraser: the paintbrush's options plus `gimperaseroptions.c`'s.
pub fn eraser_options() -> Vec<ToolOptionSpec> {
    let mut specs = paint_options();
    specs.retain(|s| s.param.name != "mode");
    specs.extend(jitter_force_options());
    specs.push(hard_option());
    specs.push(spec("anti-erase", "Anti erase", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Eraser"));
    specs
}

/// Airbrush: the paintbrush's options (no "Incremental", `gimppaintoptions-gui.c`) plus `gimpairbrushoptions.c`'s.
pub fn airbrush_options() -> Vec<ToolOptionSpec> {
    let mut specs = paint_options();
    specs.retain(|s| s.param.name != "incremental");
    specs.extend(jitter_force_options());
    let percent = |name: &str, label: &str, default: f64| spec(name, label, ParamType::Float, Value::Float(default), Some((0.0, 100.0)), OptionWidget::Slider, "Airbrush");
    specs.push(percent("rate", "Rate", 50.0));
    specs.push(percent("flow", "Flow", 10.0));
    specs.push(spec("motion-only", "Motion only", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Airbrush"));
    specs.extend(expand_options());
    specs
}

/// Ink (`gimpinkoptions.c`): mode, opacity and the stabilizer as for the paintbrush, then the nib's own options.
pub fn ink_options() -> Vec<ToolOptionSpec> {
    let mut specs = paint_options();
    specs.retain(|s| matches!(s.param.name.as_str(), "mode" | "opacity" | "stabilizer"));
    let d = InkSettings::default();
    let number = |name: &str, label: &str, default: f32, range: (f64, f64), group: &str| {
        spec(name, label, ParamType::Float, Value::Float((default as f64 * 1000.0).round() / 1000.0), Some(range), OptionWidget::Slider, group)
    };
    let shapes = [("circle", "Circle"), ("square", "Square"), ("diamond", "Diamond")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    specs.extend([
        number("size", "Size", d.size, (0.0, 200.0), "Ink"),
        number("size-sensitivity", "Size sensitivity", d.size_sensitivity, (0.0, 1.0), "Sensitivity"),
        number("vel-sensitivity", "Speed sensitivity", d.vel_sensitivity, (0.0, 1.0), "Sensitivity"),
        number("tilt-sensitivity", "Tilt sensitivity", d.tilt_sensitivity, (0.0, 1.0), "Sensitivity"),
        number("tilt-angle", "Tilt angle", d.tilt_angle, (-90.0, 90.0), "Sensitivity"),
        spec("blob-type", "Shape", ParamType::String, Value::String("circle".into()), None, OptionWidget::Choice(shapes), "Nib"),
        number("blob-aspect", "Aspect ratio", d.aspect, (1.0, 10.0), "Nib"),
        number("blob-angle", "Angle", d.angle, (-180.0, 180.0), "Nib"),
    ]);
    specs
}

pub fn ink_settings(options: &ToolOptions) -> InkSettings {
    let d = InkSettings::default();
    let get = |name: &str, default: f32| options.float(name).map_or(default, |v| v as f32);
    let shape = match options.get("blob-type") {
        Some(Value::String(s)) if s == "square" => InkShape::Square,
        Some(Value::String(s)) if s == "diamond" => InkShape::Diamond,
        _ => InkShape::Circle,
    };
    InkSettings {
        size: get("size", d.size),
        size_sensitivity: get("size-sensitivity", d.size_sensitivity),
        vel_sensitivity: get("vel-sensitivity", d.vel_sensitivity),
        tilt_sensitivity: get("tilt-sensitivity", d.tilt_sensitivity),
        tilt_angle: get("tilt-angle", d.tilt_angle),
        shape,
        aspect: get("blob-aspect", d.aspect),
        angle: get("blob-angle", d.angle),
    }
}

pub fn stabilizer_name(k: StabilizerKind) -> &'static str {
    match k {
        StabilizerKind::Raw => "raw",
        StabilizerKind::Curve => "curve",
        StabilizerKind::Smooth => "smooth",
        StabilizerKind::SmoothCurve => "smooth-curve",
    }
}

pub fn stabilizer_kind(name: &str) -> Option<StabilizerKind> {
    StabilizerKind::ALL.iter().copied().find(|k| stabilizer_name(*k) == name)
}

fn region_options() -> Vec<ToolOptionSpec> {
    let g = "Region";
    vec![
        spec("threshold", "Threshold", ParamType::Float, Value::Float(15.0), Some((0.0, 255.0)), OptionWidget::Slider, g),
        spec("antialias", "Antialiasing", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, g),
        spec("select_transparent", "Select transparent areas", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, g),
        spec("sample_merged", "Sample merged", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g),
        // `gimpregionselectoptions.c` `select-criterion`,預設 composite。
        spec(
            "select-criterion",
            "Select by",
            ParamType::String,
            Value::String("composite".into()),
            None,
            OptionWidget::Choice(SELECT_CRITERIA.iter().map(|(v, l, _)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect()),
            g,
        ),
        // GIMP `gimpselectionoptions.c`:預設關,半徑 0–100、預設 10。
        spec("feather", "Feather edges", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g),
        spec("feather-radius", "Radius", ParamType::Float, Value::Float(10.0), Some((0.0, 100.0)), OptionWidget::Slider, g),
    ]
}

/// Rectangle and ellipse select: `gimpselectionoptions.c` (`antialias` TRUE, `feather` FALSE, `feather-radius`
/// 0..100 default 10), `gimprectangleselectoptions.c` (`round-corners` FALSE, `corner-radius` 0..10000 default 10;
/// rectangle only, as in GIMP) and `gimprectangleoptions.c` (`fixed-center` FALSE, "Expand from center").
/// `lock-to-view` is **not** a GIMP option: it makes the corner radius a size on screen (default off).
pub fn shape_select_options(rect: bool) -> Vec<ToolOptionSpec> {
    let g = "Selection";
    let yes = || vec![Value::Bool(true)];
    let mut v = vec![
        spec("antialias", "Antialiasing", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, g),
        spec("feather", "Feather edges", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g),
        shown_when(
            spec("feather-radius", "Radius", ParamType::Float, Value::Float(10.0), Some((0.0, 100.0)), OptionWidget::Slider, g),
            [("feather", yes())],
        ),
    ];
    if rect {
        v.push(spec("round-corners", "Rounded corners", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g));
        v.push(shown_when(
            spec("corner-radius", "Corner radius", ParamType::Float, Value::Float(10.0), Some((0.0, 10_000.0)), OptionWidget::Slider, g),
            [("round-corners", yes())],
        ));
        // Extension, not in GIMP (its corner radius is always in image pixels): like the paint tools' "Lock brush to
        // view", the radius is in screen pixels and is converted with the zoom at the time of the drag.
        v.push(shown_when(
            spec("lock-to-view", "Lock radius to view", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g),
            [("round-corners", yes())],
        ));
    }
    v.push(spec("fixed-center", "Expand from center", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Rectangle"));
    fixed_rule_options(&mut v);
    // `gimprectangleselectoptions.c`: `highlight` (off), `highlight-opacity` (0.5); `guide` (none). The ellipse select
    // has them too, its options derive from these.
    let g = "Rectangle";
    v.push(spec("highlight", "Highlight", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g));
    v.push(shown_when(
        spec("highlight-opacity", "Highlight opacity", ParamType::Float, Value::Float(0.5), Some((0.0, 1.0)), OptionWidget::Slider, g),
        [("highlight", vec![Value::Bool(true)])],
    ));
    v.push(spec("guide", "Guides", ParamType::String, Value::String("none".into()), None, OptionWidget::Choice(guide_choices()), g));
    v
}

/// `GimpGuidesType` without "Line spacing", which draws nothing on a rectangle.
fn guide_choices() -> Vec<OptionChoice> {
    [
        ("none", "No guides"),
        ("center-lines", "Center lines"),
        ("thirds", "Rule of thirds"),
        ("fifths", "Rule of fifths"),
        ("golden", "Golden sections"),
        ("diagonals", "Diagonal lines"),
        ("n-lines", "Number of lines"),
    ]
    .into_iter()
    .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
    .collect()
}

/// The fixed rule of the rectangle tools (selection and crop).
fn fixed_rule_options(v: &mut Vec<ToolOptionSpec>) {
    let yes = || vec![Value::Bool(true)];
    // `gimprectangleoptions.c`: `fixed-rule-active` (off), `fixed-rule` (aspect), the desired width / height (100) and
    // the aspect numerator / denominator (1:1). GIMP keeps separate values for the Size rule
    // (`desired-fixed-size-width/height`); here Size reuses the width and height, to keep four fields instead of six.
    // The bar shows only what the chosen rule reads: aspect -> the two aspect fields, width -> Width, height -> Height,
    // size -> both.
    let rules = [("aspect", "Aspect ratio"), ("width", "Width"), ("height", "Height"), ("size", "Size")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    let g = "Rectangle";
    let rule = |names: &[&str]| names.iter().map(|n| Value::String((*n).into())).collect::<Vec<_>>();
    v.push(spec("fixed-rule-active", "Fixed", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g));
    v.push(shown_when(
        spec("fixed-rule", "Fixed rule", ParamType::String, Value::String("aspect".into()), None, OptionWidget::Choice(rules), g),
        [("fixed-rule-active", yes())],
    ));
    for (name, label, default, names) in [
        ("aspect-numerator", "Aspect width", 1.0, &["aspect"][..]),
        ("aspect-denominator", "Aspect height", 1.0, &["aspect"][..]),
        ("fixed-width", "Width", 100.0, &["width", "size"][..]),
        ("fixed-height", "Height", 100.0, &["height", "size"][..]),
    ] {
        let min = if name.starts_with("aspect") { 0.001 } else { 0.0 };
        v.push(shown_when(
            spec(name, label, ParamType::Float, Value::Float(default), Some((min, 32_768.0)), OptionWidget::Slider, g),
            [("fixed-rule-active", yes()), ("fixed-rule", rule(names))],
        ));
    }
}

/// `spec` that the option bar shows only while every `(option, accepted values)` holds.
pub(super) fn shown_when<const N: usize>(mut s: ToolOptionSpec, when: [(&str, Vec<Value>); N]) -> ToolOptionSpec {
    s.when = when.into_iter().map(|(name, values)| (name.to_string(), values)).collect();
    s
}

/// Free select: the selection options without the rectangle's "Expand from center" (`gimpfreeselecttool.c` uses
/// `GimpSelectionOptions`: antialias, feather edges, radius).
pub fn free_select_options() -> Vec<ToolOptionSpec> {
    shape_select_options(false).into_iter().filter(|o| o.group != "Rectangle").collect()
}

/// Intelligent Scissors: the selection options plus "Interactive boundary" (`gimpiscissorsoptions.c`, default off).
pub fn iscissors_options() -> Vec<ToolOptionSpec> {
    let mut v = free_select_options();
    v.push(spec("interactive", "Interactive boundary", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Scissors"));
    v
}

/// Fuzzy select (magic wand): the region options plus connectivity.
pub fn fuzzy_select_options() -> Vec<ToolOptionSpec> {
    let mut v = region_options();
    let g = "Region";
    v.push(spec("diagonal", "Diagonal neighbors", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g));
    v.push(spec("contiguous", "Contiguous", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, g));
    v.push(draw_mask_option());
    v
}

/// `gimpregionselectoptions.c` `draw-mask`(預設關):拖曳時把會選到的區域塗色。
fn draw_mask_option() -> ToolOptionSpec {
    spec("draw-mask", "Draw mask", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Region")
}

/// Select by color: GIMP's tool has no connectivity options (it selects every similar pixel).
pub fn by_color_select_options() -> Vec<ToolOptionSpec> {
    let mut v = region_options();
    v.push(draw_mask_option());
    v
}

/// The "Select by" choices: option value, label (GIMP's enum descriptions) and criterion.
const SELECT_CRITERIA: [(&str, &str, SelectCriterion); 11] = [
    ("composite", "Composite", SelectCriterion::Composite),
    ("red", "Red", SelectCriterion::Red),
    ("green", "Green", SelectCriterion::Green),
    ("blue", "Blue", SelectCriterion::Blue),
    ("hsv-hue", "HSV Hue", SelectCriterion::HsvHue),
    ("hsv-saturation", "HSV Saturation", SelectCriterion::HsvSaturation),
    ("hsv-value", "HSV Value", SelectCriterion::HsvValue),
    ("lch-lightness", "LCh Lightness", SelectCriterion::LchLightness),
    ("lch-chroma", "LCh Chroma", SelectCriterion::LchChroma),
    ("lch-hue", "LCh Hue", SelectCriterion::LchHue),
    ("alpha", "Alpha", SelectCriterion::Alpha),
];

/// The engine's wand options from the option values. `contiguous_when_unset` is the by-color tool's `false`.
pub fn wand_options(o: &ToolOptions, contiguous_when_unset: bool) -> WandOptions {
    let d = WandOptions::default();
    WandOptions {
        threshold: o.float("threshold").map_or(d.threshold, |t| t as f32),
        antialias: o.bool("antialias").unwrap_or(d.antialias),
        select_transparent: o.bool("select_transparent").unwrap_or(d.select_transparent),
        diagonal: o.bool("diagonal").unwrap_or(d.diagonal),
        contiguous: o.bool("contiguous").unwrap_or(contiguous_when_unset),
        sample_merged: o.bool("sample_merged").unwrap_or(d.sample_merged),
        feather_radius: match o.bool("feather") {
            Some(true) => o.float("feather-radius").map_or(10.0, |r| r as f32),
            _ => d.feather_radius,
        },
        criterion: match o.get("select-criterion") {
            Some(Value::String(n)) => SELECT_CRITERIA.iter().find(|(v, ..)| v == n).map_or(d.criterion, |c| c.2),
            _ => d.criterion,
        },
        line_art: None,
    }
}

/// Crop: GIMP `gimpcropoptions.c` `delete-pixels` (FALSE). Not here: `allow-growing` (the crop frame is the selection,
/// which cannot leave the image), "Selected layers only" and "Fill with" (they need to resize one layer) and the
/// rectangle options.
pub fn crop_options() -> Vec<ToolOptionSpec> {
    // `gimpcropoptions.c` (`allow-growing` FALSE) and `gimprectangleoptions.c` (`guide` none).
    let guides = guide_choices();
    // `GimpFillType` without the pattern and middle gray.
    let fills = [("transparent", "Transparency"), ("foreground", "Foreground color"), ("background", "Background color"), ("white", "White")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    let mut v = vec![
        spec("delete-pixels", "Delete cropped pixels", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Crop"),
        spec("allow-growing", "Allow growing", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Crop"),
        spec("guide", "Guides", ParamType::String, Value::String("none".into()), None, OptionWidget::Choice(guides), "Crop"),
        spec("shrink-merged", "Shrink merged", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Crop"),
        spec("highlight", "Highlight", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Crop"),
        shown_when(spec("highlight-opacity", "Highlight opacity", ParamType::Float, Value::Float(0.5), Some((0.0, 1.0)), OptionWidget::Slider, "Crop"), [("highlight", vec![Value::Bool(true)])]),
        spec("layer-only", "Selected layers only", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Crop"),
        spec("fill-type", "Fill with", ParamType::String, Value::String("transparent".into()), None, OptionWidget::Choice(fills), "Crop"),
    ];
    fixed_rule_options(&mut v);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shape_select_defaults_are_gimps() {
        let r = defaults(&shape_select_options(true));
        assert_eq!(r.get("antialias"), Some(&Value::Bool(true)));
        assert_eq!(r.get("feather"), Some(&Value::Bool(false)));
        assert_eq!(r.float("feather-radius"), Some(10.0));
        assert_eq!(r.get("round-corners"), Some(&Value::Bool(false)));
        assert_eq!(r.float("corner-radius"), Some(10.0));
        assert_eq!(r.get("lock-to-view"), Some(&Value::Bool(false)), "an extension, off by default");
        assert_eq!(r.get("fixed-center"), Some(&Value::Bool(false)));
        assert!(shape_select_options(false).iter().all(|s| s.param.name != "round-corners" && s.param.name != "corner-radius"));
        let radius = shape_select_options(true).into_iter().find(|s| s.param.name == "corner-radius").unwrap();
        assert_eq!(radius.param.range, Some((0.0, 10_000.0)));
    }

    fn defaults(specs: &[ToolOptionSpec]) -> ToolOptions {
        ToolOptions::defaults(specs)
    }

    /// The bar shows only the options the current choices read.
    #[test]
    fn the_selection_bar_shows_only_what_the_chosen_rule_reads() {
        let specs = shape_select_options(true);
        let shown = |set: &[(&str, Value)]| {
            let mut o = defaults(&specs);
            for (n, v) in set {
                o.set(n, v.clone());
            }
            specs.iter().filter(|s| s.visible(&o)).map(|s| s.param.name.clone()).collect::<Vec<_>>()
        };
        let rule = |r: &str| [("fixed-rule-active", Value::Bool(true)), ("fixed-rule", Value::String(r.into()))];
        let base = ["antialias", "feather", "round-corners", "fixed-center", "fixed-rule-active", "highlight", "guide"];
        assert_eq!(shown(&[]), base, "everything else is hidden by default");
        assert_eq!(shown(&rule("aspect"))[5..], ["fixed-rule", "aspect-numerator", "aspect-denominator", "highlight", "guide"]);
        assert_eq!(shown(&rule("width"))[5..], ["fixed-rule", "fixed-width", "highlight", "guide"]);
        assert_eq!(shown(&rule("height"))[5..], ["fixed-rule", "fixed-height", "highlight", "guide"]);
        assert_eq!(shown(&rule("size"))[5..], ["fixed-rule", "fixed-width", "fixed-height", "highlight", "guide"]);
        // A rule that is chosen but not active shows nothing.
        assert_eq!(shown(&[("fixed-rule", Value::String("size".into()))]), base);
        assert!(shown(&[("feather", Value::Bool(true))]).contains(&"feather-radius".to_string()));
        let corners = shown(&[("round-corners", Value::Bool(true))]);
        assert!(corners.contains(&"corner-radius".to_string()) && corners.contains(&"lock-to-view".to_string()));
    }

    #[test]
    fn paint_defaults_are_gimps() {
        let o = defaults(&paint_options());
        assert_eq!(o.float("opacity"), Some(1.0));
        assert_eq!(o.float("hardness"), Some(0.5));
        assert_eq!(o.get("lock-to-view"), Some(&Value::Bool(false)));
        assert_eq!(o.float("size"), Some(20.0)); // DEFAULT_BRUSH_SIZE
        assert_eq!(o.float("spacing"), Some(0.1)); // DEFAULT_BRUSH_SPACING
        let size = paint_options().into_iter().find(|s| s.param.name == "size").unwrap();
        assert_eq!(size.param.range, Some((1.0, 10_000.0))); // 1.0 .. GIMP_BRUSH_MAX_SIZE
        let spacing = paint_options().into_iter().find(|s| s.param.name == "spacing").unwrap();
        assert_eq!(spacing.param.range, Some((0.01, 50.0)));
    }

    #[test]
    fn the_wand_defaults_equal_the_engine_defaults_which_are_gimps() {
        // threshold 15, antialias on, select-transparent on, diagonal off, contiguous on, sample-merged off.
        let o = defaults(&fuzzy_select_options());
        assert_eq!(wand_options(&o, true), WandOptions::default());
        let threshold = fuzzy_select_options().into_iter().find(|s| s.param.name == "threshold").unwrap();
        assert_eq!(threshold.param.range, Some((0.0, 255.0)));
    }

    #[test]
    fn select_by_color_selects_everywhere_similar_and_has_no_connectivity_options() {
        let specs = by_color_select_options();
        assert!(specs.iter().all(|s| s.param.name != "contiguous" && s.param.name != "diagonal"));
        let w = wand_options(&defaults(&specs), false);
        assert!(!w.contiguous);
        assert_eq!(WandOptions { contiguous: true, ..w }, WandOptions::default());
    }

    #[test]
    fn option_values_map_onto_the_engine_options() {
        let mut o = defaults(&fuzzy_select_options());
        o.set("threshold", Value::Float(40.0));
        o.set("diagonal", Value::Bool(true));
        o.set("contiguous", Value::Bool(false));
        let w = wand_options(&o, true);
        assert_eq!((w.threshold, w.diagonal, w.contiguous), (40.0, true, false));
    }

    #[test]
    fn the_stabilizer_is_a_choice_that_defaults_to_smooth_and_is_fixed_at_the_press() {
        let s = paint_options().into_iter().find(|s| s.param.name == "stabilizer").unwrap();
        assert_eq!(s.param.default, Some(Value::String("smooth".into())));
        assert_eq!(s.scope, OptionScope::Snapshot);
        assert!(s.coerce(&Value::String("raw".into())).is_ok());
        assert!(s.coerce(&Value::String("nope".into())).is_err());
        for k in StabilizerKind::ALL {
            assert_eq!(stabilizer_kind(stabilizer_name(k)), Some(k));
        }
    }

    #[test]
    fn coerce_checks_type_range_and_choices() {
        let size = paint_options().into_iter().find(|s| s.param.name == "size").unwrap();
        assert_eq!(size.coerce(&Value::Float(50_000.0)), Ok(Value::Float(10_000.0)));
        assert_eq!(size.coerce(&Value::Float(0.0)), Ok(Value::Float(1.0)));
        assert_eq!(size.coerce(&Value::Int(30)), Ok(Value::Float(30.0)));
        assert_eq!(size.coerce(&Value::Bool(true)), Err("option size: wrong type".to_string()));
    }
}
