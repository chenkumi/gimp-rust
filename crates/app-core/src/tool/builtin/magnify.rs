//! Zoom: click to step in or out around the pointer, drag to zoom to a rectangle. Changes the view only.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpmagnifytool.c` (`button_release`, `motion`, `modifier_key`, shortcut
//! "Z"), `gimpmagnifyoptions.c` (`zoom-type` in), `libgimpwidgets/gimpzoommodel.c` (`gimp_zoom_model_zoom_step`).
//!
//! Not aligned: "Auto-resize window" (only for GIMP's multi-window mode). The view keeps its own zoom limits, which are
//! narrower than GIMP's 1/256..256.

use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::Value;

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Mods, OptionChoice, OptionScope, OptionWidget,
    Overlay, OverlayShape, OverlayStyle, PointerEvent, PointerPhase, ReleaseKind, Shortcut, Tool, ToolEnv, ToolId,
    ToolInfo, ToolOptionSpec, ToolOutput, ToolTraits, ViewAction,
};

pub const MAGNIFY: &str = "gimp:zoom";

/// GIMP's zoom presets (fractions close to sqrt(2)^k).
const PRESETS: [f64; 33] = [
    1.0 / 256.0, 1.0 / 180.0, 1.0 / 128.0, 1.0 / 90.0, 1.0 / 64.0, 1.0 / 45.0, 1.0 / 32.0, 1.0 / 23.0, 1.0 / 16.0,
    1.0 / 11.0, 1.0 / 8.0, 2.0 / 11.0, 1.0 / 4.0, 1.0 / 3.0, 1.0 / 2.0, 2.0 / 3.0, 1.0, 3.0 / 2.0, 2.0, 3.0, 4.0,
    11.0 / 2.0, 8.0, 11.0, 16.0, 23.0, 32.0, 45.0, 64.0, 90.0, 128.0, 180.0, 256.0,
];

/// The next preset in the given direction, at least a factor of 1.1 (`ZOOM_MIN_STEP`) away.
pub fn zoom_step(out: bool, scale: f64) -> f64 {
    if out {
        let limit = scale / 1.1;
        PRESETS.iter().copied().take_while(|p| *p < limit).last().unwrap_or(PRESETS[0])
    } else {
        let limit = scale * 1.1;
        PRESETS.iter().copied().find(|p| *p > limit).unwrap_or(PRESETS[PRESETS.len() - 1])
    }
}

pub fn magnify_info() -> ToolInfo {
    let dir = |value: &str, label: &str| OptionChoice { value: Value::String(value.into()), label: label.into() };
    ToolInfo {
        id: ToolId::new(MAGNIFY),
        label: "Zoom".into(),
        group: "View".into(),
        icon: "zoom".into(),
        shortcut: Some(Shortcut { key: Key::Char('z'), mods: Mods::default() }),
        options: vec![ToolOptionSpec {
            param: ParamSpec {
                name: "zoom_type".into(),
                label: "Direction".into(),
                ty: ParamType::String,
                default: Some(Value::String("in".into())),
                range: None,
            },
            group: "Zoom".into(),
            widget: OptionWidget::Choice(vec![dir("in", "Zoom in"), dir("out", "Zoom out")]),
            scope: OptionScope::PerTool,
            when: vec![],
        }],
        traits: ToolTraits { wants_click: true, preserve: true, ..Default::default() },
    }
}

pub struct MagnifyTool {
    info: ToolInfo,
    start: Option<(f32, f32)>,
}

impl MagnifyTool {
    pub fn new() -> Self {
        Self { info: magnify_info(), start: None }
    }

    fn drop_drag(&mut self) -> ToolOutput {
        let had = self.start.take().is_some();
        ToolOutput { overlay: had.then(Overlay::empty), ..Default::default() }
    }
}

impl Default for MagnifyTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for MagnifyTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.drop_drag()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                self.start = Some(e.pos);
                ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() }
            }
            PointerPhase::Move => match self.start {
                Some(from) => ToolOutput::none()
                    .with_overlay(Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from, to: e.pos })),
                None => ToolOutput::none(),
            },
            PointerPhase::Up => {
                let Some(from) = self.start else { return ToolOutput::none() };
                let mut out = self.drop_drag();
                // Ctrl reverses the direction while held.
                let zoom_out = matches!(env.options.get("zoom_type"), Some(Value::String(t)) if t == "out") != e.mods.ctrl;
                match e.release {
                    Some(ReleaseKind::Click | ReleaseKind::NoMotion) => {
                        let scale = 1.0 / e.image_per_screen.max(1e-6) as f64;
                        let factor = (zoom_step(zoom_out, scale) / scale) as f32;
                        out.actions.push(Action::View(ViewAction::ZoomAt { at: e.pos, factor }));
                    }
                    Some(ReleaseKind::Cancel) => {}
                    _ => out.actions.push(Action::View(ViewAction::ZoomToRect { from, to: e.pos, out: zoom_out })),
                }
                out
            }
            PointerPhase::Cancel => self.drop_drag(),
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.start.is_some() {
            return self.drop_drag().consumed();
        }
        ToolOutput::none()
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_are_gimps_presets_at_least_ten_percent_away() {
        assert_eq!(zoom_step(false, 1.0), 1.5);
        assert_eq!(zoom_step(true, 1.0), 2.0 / 3.0);
        assert_eq!(zoom_step(false, 0.95), 1.5, "95% does not jump to 100%");
        assert_eq!(zoom_step(true, 1.05), 2.0 / 3.0);
        assert_eq!(zoom_step(false, 256.0), 256.0);
    }
}
