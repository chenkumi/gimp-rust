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
use gimp_engine::command::WandOptions;
use gimp_engine::Value;

use crate::tool::{OptionChoice, OptionScope, OptionWidget, ToolOptionSpec, ToolOptions};
use crate::StabilizerKind;

fn spec(name: &str, label: &str, ty: ParamType, default: Value, range: Option<(f64, f64)>, widget: OptionWidget, group: &str) -> ToolOptionSpec {
    ToolOptionSpec {
        param: ParamSpec { name: name.into(), label: label.into(), ty, default: Some(default), range },
        group: group.into(),
        widget,
        scope: OptionScope::PerTool,
    }
}

/// Move: GIMP `gimpmoveoptions.c` `move-current`. GIMP's default is off (pick the layer under the pointer); here it is
/// on, so the layer selected in the layer list is the one that moves.
pub fn move_options() -> Vec<ToolOptionSpec> {
    vec![spec("move-current", "Move the active layer", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, "Move")]
}

/// Rotate / Scale: GIMP `gimptransformoptions.c` `interpolation` (linear) and `gimptransformgridoptions.c`
/// `constrain-rotate` (off) / `constrain-scale` (on).
pub fn transform_options(rotate: bool) -> Vec<ToolOptionSpec> {
    let choices = [("none", "None"), ("linear", "Linear"), ("cubic", "Cubic")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    let label = if rotate { "15 degree steps" } else { "Keep aspect" };
    let default = Value::String("linear".into());
    vec![
        spec("interpolation", "Interpolation", ParamType::String, default, None, OptionWidget::Choice(choices), "Transform"),
        spec("constrain", label, ParamType::Bool, Value::Bool(!rotate), None, OptionWidget::Checkbox, "Transform"),
    ]
}

/// Flip: GIMP `gimpflipoptions.c` `flip-type`, default horizontal.
pub fn flip_options() -> Vec<ToolOptionSpec> {
    let choices = [("horizontal", "Horizontal"), ("vertical", "Vertical")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
    let default = Value::String("horizontal".into());
    vec![spec("flip-type", "Direction", ParamType::String, default, None, OptionWidget::Choice(choices), "Flip")]
}

/// Bucket fill: GIMP `gimpbucketfilloptions.c` (fill foreground, similar colours, threshold 15, antialiasing and
/// transparent areas on, sample merged and diagonal neighbours off). Opacity is in percent for the option bar.
pub fn bucket_fill_options() -> Vec<ToolOptionSpec> {
    let choice = |values: [(&str, &str); 2]| {
        let choices = values.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() });
        OptionWidget::Choice(choices.collect())
    };
    let text = |v: &str| Value::String(v.into());
    let mut v = vec![
        spec("fill-mode", "Fill", ParamType::String, text("fg"), None, choice([("fg", "FG color"), ("bg", "BG color")]), "Fill"),
        spec("fill-area", "Area", ParamType::String, text("similar"), None, choice([("similar", "Similar colors"), ("selection", "Selection")]), "Fill"),
        spec("opacity", "Opacity", ParamType::Float, Value::Float(100.0), Some((0.0, 100.0)), OptionWidget::Slider, "Fill"),
    ];
    v.extend(region_options());
    v.push(spec("diagonal", "Diagonal neighbors", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, "Region"));
    v
}

/// Brush and eraser.
pub fn paint_options() -> Vec<ToolOptionSpec> {
    let choices = StabilizerKind::ALL
        .iter()
        .map(|k| OptionChoice { value: Value::String(stabilizer_name(*k).into()), label: k.label().into() })
        .collect();
    vec![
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
        // Read when the stroke starts: changing it mid-stroke must not swap the filter under the pen.
        ToolOptionSpec {
            scope: OptionScope::Snapshot,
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
    ]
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
        // GIMP `gimpselectionoptions.c`:預設關,半徑 0–100、預設 10。
        spec("feather", "Feather edges", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g),
        spec("feather-radius", "Radius", ParamType::Float, Value::Float(10.0), Some((0.0, 100.0)), OptionWidget::Slider, g),
    ]
}

/// Fuzzy select (magic wand): the region options plus connectivity.
pub fn fuzzy_select_options() -> Vec<ToolOptionSpec> {
    let mut v = region_options();
    let g = "Region";
    v.push(spec("diagonal", "Diagonal neighbors", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, g));
    v.push(spec("contiguous", "Contiguous", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox, g));
    v
}

/// Select by color: GIMP's tool has no connectivity options (it selects every similar pixel).
pub fn by_color_select_options() -> Vec<ToolOptionSpec> {
    region_options()
}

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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults(specs: &[ToolOptionSpec]) -> ToolOptions {
        ToolOptions::defaults(specs)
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
