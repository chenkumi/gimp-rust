//! Gradient: drag from the start to the end of the gradient.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpgradienttool.c` (a drag defines start and end, release
//! commits; the gradient is drawn in Normal mode over the selection), defaults from `gimpgradientoptions.c` (shape
//! linear, repeat none, offset 0, no reverse). Colours come from the active gradient (`FG to BG (RGB)` by default).
//!
//! Not aligned: no editable start / end handles or stops after the drag (the gradient is committed on release);
//! Shapeburst shapes, dithering and adaptive supersampling are not available.

use gimp_engine::command::{GradientOptions, GradientRepeat, GradientShape};
use gimp_engine::{Command, Value};

use super::options::gradient_options;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Mods, Overlay, OverlayShape, OverlayStyle, PointerEvent,
    PointerPhase, ReleaseKind, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const GRADIENT: &str = "gimp:gradient";

/// Shortcut from `gimpgradienttool.c` (G).
pub fn gradient_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(GRADIENT),
        label: "Gradient".into(),
        group: "Paint".into(),
        icon: "gradient".into(),
        shortcut: Some(Shortcut { key: Key::Char('g'), mods: Mods::default() }),
        options: gradient_options(),
        traits: ToolTraits::default(),
    }
}

pub struct GradientTool {
    info: ToolInfo,
    start: Option<(f32, f32)>,
}

impl GradientTool {
    pub fn new() -> Self {
        Self { info: gradient_info(), start: None }
    }

    fn line(&self, to: (f32, f32)) -> ToolOutput {
        let shapes = self.start.map(|s| (OverlayStyle::Rubber, OverlayShape::Polyline { points: vec![s, to], closed: false }));
        ToolOutput { overlay: Some(Overlay { shapes: shapes.into_iter().collect() }), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }
}

impl Default for GradientTool {
    fn default() -> Self {
        Self::new()
    }
}

/// The tool options as the engine's [`GradientOptions`].
pub fn options_of(env: &ToolEnv) -> GradientOptions {
    let is = |name: &str, value: &str| matches!(env.options.get(name), Some(Value::String(s)) if s == value);
    let shape = [
        ("linear", GradientShape::Linear),
        ("bilinear", GradientShape::BiLinear),
        ("radial", GradientShape::Radial),
        ("square", GradientShape::Square),
        ("conical-symmetric", GradientShape::ConicalSymmetric),
        ("conical-asymmetric", GradientShape::ConicalAsymmetric),
        ("spiral-clockwise", GradientShape::SpiralClockwise),
        ("spiral-anticlockwise", GradientShape::SpiralAnticlockwise),
    ]
    .into_iter()
    .find(|(n, _)| is("shape", n))
    .map_or(GradientShape::Linear, |(_, s)| s);
    let repeat = [("sawtooth", GradientRepeat::Sawtooth), ("triangular", GradientRepeat::Triangular), ("truncate", GradientRepeat::Truncate)]
        .into_iter()
        .find(|(n, _)| is("repeat", n))
        .map_or(GradientRepeat::None, |(_, r)| r);
    GradientOptions { shape, repeat, reverse: env.options.bool("reverse").unwrap_or(false), offset: env.options.float("offset").unwrap_or(0.0) }
}

impl Tool for GradientTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.start = None;
        ToolOutput::none().with_overlay(Overlay::empty())
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                self.start = Some(e.pos);
                self.line(e.pos)
            }
            PointerPhase::Move => self.line(e.pos),
            PointerPhase::Up => {
                let Some(start) = self.start.take() else { return ToolOutput::none() };
                let clear = ToolOutput::none().with_overlay(Overlay::empty());
                if e.release == Some(ReleaseKind::Cancel) {
                    return clear;
                }
                let Some(layer) = env.active_layer else {
                    return ToolOutput { actions: vec![Action::Message("No active layer".into())], ..clear };
                };
                let Some(gradient) = env.gradient.cloned() else {
                    return ToolOutput { actions: vec![Action::Message("No gradient".into())], ..clear };
                };
                // A click without a drag draws nothing (GIMP waits for the end point).
                if start == e.pos {
                    return clear;
                }
                let opacity = (env.options.float("opacity").unwrap_or(100.0) / 100.0) as f32;
                let command = Command::Gradient {
                    doc: env.doc,
                    layer,
                    gradient,
                    start: (start.0 as f64, start.1 as f64),
                    end: (e.pos.0 as f64, e.pos.1 as f64),
                    options: options_of(env),
                    fg: env.fg,
                    bg: env.bg,
                    opacity,
                };
                ToolOutput { actions: vec![Action::Task { label: "Gradient".into(), command }], ..clear }
            }
            PointerPhase::Cancel => {
                self.start = None;
                ToolOutput::none().with_overlay(Overlay::empty())
            }
            PointerPhase::Hover => ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() },
        }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.start.take().is_some() {
            return ToolOutput { consumed: true, ..Default::default() }.with_overlay(Overlay::empty());
        }
        ToolOutput::none()
    }
}
