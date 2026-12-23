//! Color picker: press or drag on the image to set the foreground or background colour.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpcolortool.c` (`button_press`, `motion`, `button_release`, `real_picked`),
//! `gimpcolorpickertool.c` (shortcut "O", Ctrl toggles the target), `gimpcolorpickeroptions.c` (`sample-average`
//! FALSE, `pick-target` foreground), `gimpcoloroptions.c` (`sample-merged` TRUE, `average-radius` 3, 1..300),
//! `app/core/gimpcontext.c` (`set_foreground` forces an opaque colour).
//!
//! The info window (`use-info-window`, default off) is `Action::Info`: the pixel position and the picked colour as 8-bit
//! values and percentages, hex and HSV (GIMP's two colour frames default to Pixel and RGB percent).
//!
//! Not aligned: no LCh / LAB / CMYK in the info window, Shift does not toggle it, and there is no "add to palette" target
//! (the bundled palettes are read-only and there are no user palettes).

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
    let targets = vec![target("foreground", "Foreground"), target("background", "Background"), target("palette", "Add to palette"), target("none", "Pick only")];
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
            spec("use-info-window", "Use info window", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox),
            spec("pick_target", "Pick target", ParamType::String, Value::String("foreground".into()), None, OptionWidget::Choice(targets)),
        ],
        // GIMP: not destructive, so document changes leave it alone.
        traits: ToolTraits { preserve: true, ..Default::default() },
    }
}

/// The info window's rows for the pixel at `at`.
fn info_rows(at: (i32, i32), c: Rgba) -> Vec<(String, String)> {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let both = |v: f32| format!("{}  ({:.1}%)", byte(v), v.clamp(0.0, 1.0) * 100.0);
    let (h, s, v) = crate::sample::to_hsv(c);
    [
        ("X, Y", format!("{}, {}", at.0, at.1)),
        ("Red", both(c.r)),
        ("Green", both(c.g)),
        ("Blue", both(c.b)),
        ("Alpha", both(c.a)),
        ("Hex", format!("{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))),
        ("HSV", format!("{:.0}°  {:.1}%  {:.1}%", h * 360.0, s * 100.0, v * 100.0)),
    ]
    .map(|(label, value)| (label.to_string(), value))
    .to_vec()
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
        let info = if o.bool("use-info-window").unwrap_or(false) { info_rows(at, c) } else { Vec::new() };
        let info = Action::Info(info);
        let color = Rgba { a: 1.0, ..c };
        // `GIMP_COLOR_PICK_TARGET_PALETTE`: one entry per click or drag, the colour where it is released.
        if matches!(o.get("pick_target"), Some(Value::String(t)) if t == "palette") {
            let mut actions = vec![info];
            if e.phase == PointerPhase::Up {
                actions.push(Action::AddPaletteColor(color));
            }
            return ToolOutput { actions, ..Default::default() };
        }
        let background = match o.get("pick_target") {
            Some(Value::String(t)) if t == "none" => return ToolOutput::action(info),
            Some(Value::String(t)) => t == "background",
            _ => false,
        };
        // Ctrl swaps foreground and background while held.
        let set = if background != e.mods.ctrl { Action::SetBackground(color) } else { Action::SetForeground(color) };
        ToolOutput { actions: vec![set, info], ..Default::default() }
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
        // The info window goes with the tool.
        ToolOutput::action(Action::Info(Vec::new()))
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
