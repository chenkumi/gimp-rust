//! Color picker: press or drag on the image to set the foreground or background colour.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpcolortool.c` (`button_press`, `motion`, `button_release`, `real_picked`),
//! `gimpcolorpickertool.c` (shortcut "O", Ctrl toggles the target), `gimpcolorpickeroptions.c` (`sample-average`
//! FALSE, `pick-target` foreground), `gimpcoloroptions.c` (`sample-merged` TRUE, `average-radius` 3, 1..300),
//! `app/core/gimpcontext.c` (`set_foreground` forces an opaque colour).
//!
//! Not aligned: the info window (`use-info-window`) and the "add to palette" target.

use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::{Rgba, Value};

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, Mods, OptionChoice, OptionScope, OptionWidget, PointerEvent,
    PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOptionSpec, ToolOutput, ToolTraits,
};

pub const COLOR_PICKER: &str = "gimp:color-picker";

fn spec(name: &str, label: &str, ty: ParamType, default: Value, range: Option<(f64, f64)>, widget: OptionWidget) -> ToolOptionSpec {
    ToolOptionSpec {
        param: ParamSpec { name: name.into(), label: label.into(), ty, default: Some(default), range },
        group: "Color Picker".into(),
        widget,
        scope: OptionScope::PerTool,
        when: vec![],
    }
}

pub fn color_picker_info() -> ToolInfo {
    let target = |value: &str, label: &str| OptionChoice { value: Value::String(value.into()), label: label.into() };
    let targets = vec![target("foreground", "Foreground"), target("background", "Background"), target("none", "Pick only")];
    ToolInfo {
        id: ToolId::new(COLOR_PICKER),
        label: "Color Picker".into(),
        group: "View".into(),
        icon: "color-picker".into(),
        shortcut: Some(Shortcut { key: Key::Char('o'), mods: Mods::default() }),
        options: vec![
            spec("sample_merged", "Sample merged", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox),
            spec("sample_average", "Sample average", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox),
            spec("average_radius", "Radius", ParamType::Float, Value::Float(3.0), Some((1.0, 300.0)), OptionWidget::Slider),
            spec("pick_target", "Pick target", ParamType::String, Value::String("foreground".into()), None, OptionWidget::Choice(targets)),
        ],
        // GIMP: not destructive, so document changes leave it alone.
        traits: ToolTraits { preserve: true, ..Default::default() },
    }
}

pub struct ColorPickerTool {
    info: ToolInfo,
    pressed: bool,
}

impl ColorPickerTool {
    pub fn new() -> Self {
        Self { info: color_picker_info(), pressed: false }
    }

    fn pick(&self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let o = env.options;
        let at = (e.pos.0.floor() as i32, e.pos.1.floor() as i32);
        let radius = if o.bool("sample_average").unwrap_or(false) { o.float("average_radius").unwrap_or(3.0).floor() as u32 } else { 0 };
        let Some(c) = env.query.sample_pixel(at, o.bool("sample_merged").unwrap_or(true), radius) else {
            return ToolOutput::none(); // outside the sampled image or layer
        };
        let color = Rgba { a: 1.0, ..c };
        let background = match o.get("pick_target") {
            Some(Value::String(t)) if t == "none" => return ToolOutput::none(),
            Some(Value::String(t)) => t == "background",
            _ => false,
        };
        // Ctrl swaps foreground and background while held.
        ToolOutput::action(if background != e.mods.ctrl { Action::SetBackground(color) } else { Action::SetForeground(color) })
    }
}

impl Default for ColorPickerTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for ColorPickerTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.pressed = false;
        ToolOutput::none()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                self.pressed = true;
                ToolOutput { cursor: Some(CursorHint::Crosshair), ..self.pick(e, env) }
            }
            PointerPhase::Move if self.pressed => self.pick(e, env),
            PointerPhase::Up if self.pressed => {
                self.pressed = false;
                self.pick(e, env)
            }
            PointerPhase::Cancel => {
                self.pressed = false;
                ToolOutput::none()
            }
            _ => ToolOutput::none(),
        }
    }

    fn busy(&self) -> bool {
        self.pressed
    }
}
