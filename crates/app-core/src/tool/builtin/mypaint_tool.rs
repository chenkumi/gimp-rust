//! MyPaint Brush (shortcut Y): a stroke painted by the MyPaint brush engine.
//!
//! Source: `app/tools/gimpmybrushtool.c`, `app/paint/gimpmybrushoptions.c` and `gimpmybrushcore.c`
//! (GPL-3.0-or-later): choosing a brush resets radius, base opacity, hardness, gain, pigment, posterize and eraser to
//! the brush's own values; the options then override them. The pixels are painted by the engine
//! (`Command::MyPaintBegin`).
//!
//! The foreground alpha multiplies the base opacity (there is no separate Opacity option). Not aligned: no symmetry
//! painting.

use std::sync::Arc;

use gimp_engine::command::{BrushSettings, MyPaintBrush, MyPaintSetting, StrokeSample};
use gimp_engine::extension::ParamType;
use gimp_engine::{Command, DocId, Value};

use super::options::spec;
use crate::mypaint_brushes;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Mods, OptionChoice, OptionWidget, PointerEvent,
    PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const MYPAINT: &str = "gimp:mypaint-brush";

const LABEL: &str = "MyPaint Brush";

/// Option name, label, brush setting, libmypaint default, range.
const OVERRIDES: [(&str, &str, &str, f32, (f64, f64)); 7] = [
    ("radius", "Radius", "radius_logarithmic", 2.0, (-2.0, 6.0)),
    ("opaque", "Base opacity", "opaque", 1.0, (0.0, 2.0)),
    ("hardness", "Hardness", "hardness", 0.8, (0.0, 1.0)),
    ("gain", "Gain", "pressure_gain_log", 0.0, (-1.8, 1.8)),
    ("pigment", "Pigment", "paint_mode", 1.0, (0.0, 1.0)),
    ("posterize", "Posterize", "posterize", 0.0, (0.0, 1.0)),
    ("posterize-num", "Posterization levels", "posterize_num", 0.05, (0.0, 1.28)),
];

/// The option values that belong to a brush.
fn brush_values(brush: &mypaint_brushes::Brush) -> Vec<(String, Value)> {
    let mut values: Vec<(String, Value)> = OVERRIDES
        .iter()
        .map(|&(option, _, setting, default, (lo, hi))| (option.to_owned(), Value::Float((brush.base(setting, default) as f64).clamp(lo, hi))))
        .collect();
    values.push(("eraser".to_owned(), Value::Bool(brush.base("eraser", 0.0) > 0.5)));
    values
}

pub fn info() -> ToolInfo {
    let brushes = mypaint_brushes::all();
    let choices = brushes.iter().map(|b| OptionChoice { value: Value::String(b.name.clone()), label: b.name.clone() }).collect();
    let first = &brushes[0];
    let initial = brush_values(first);
    let value = |name: &str| initial.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()).expect("known option");
    let mut options = vec![spec("brush", "Brush", ParamType::String, Value::String(first.name.clone()), None, OptionWidget::Choice(choices), LABEL)];
    for (name, label, _, _, range) in OVERRIDES {
        options.push(spec(name, label, ParamType::Float, value(name), Some(range), OptionWidget::Slider, LABEL));
    }
    for (name, label) in [("pigment-use", "Pigment mixing"), ("eraser", "Erase with this brush"), ("no-erasing", "No erasing effect")] {
        let initial = if name == "eraser" { value(name) } else { Value::Bool(false) };
        options.push(spec(name, label, ParamType::Bool, initial, None, OptionWidget::Checkbox, LABEL));
    }
    ToolInfo {
        id: ToolId::new(MYPAINT),
        label: LABEL.into(),
        group: "Paint".into(),
        icon: "mypaint".into(),
        shortcut: Some(Shortcut { key: Key::Char('y'), mods: Mods::default() }),
        options,
        traits: ToolTraits::default(),
    }
}

pub struct MyPaintTool {
    info: ToolInfo,
    stroke: Option<(DocId, u64)>,
}

impl MyPaintTool {
    pub fn new() -> Self {
        Self { info: info(), stroke: None }
    }

    /// The chosen brush with the options written over it.
    fn brush(env: &ToolEnv) -> Arc<MyPaintBrush> {
        let chosen = match env.options.get("brush") {
            Some(Value::String(n)) => mypaint_brushes::get(n),
            _ => None,
        };
        let mut data = chosen.unwrap_or_else(|| mypaint_brushes::all()[0].clone()).data.clone();
        let is = |name: &str| matches!(env.options.get(name), Some(Value::Bool(true)));
        let mut set = |name: &str, base: f32| match data.settings.iter_mut().find(|s| s.name == name) {
            Some(s) => s.base = base,
            None => data.settings.push(MyPaintSetting { name: name.to_owned(), base, inputs: vec![] }),
        };
        for (option, _, setting, default, _) in OVERRIDES {
            let base = env.options.float(option).map_or(default, |v| v as f32);
            set(setting, if option == "pigment" && !is("pigment-use") { 0.0 } else { base });
        }
        set("eraser", if is("eraser") { 1.0 } else { 0.0 });
        data.no_erasing = is("no-erasing");
        Arc::new(data)
    }

    fn sample(&self, e: &PointerEvent) -> Vec<Action> {
        let Some((doc, start_us)) = self.stroke else { return vec![] };
        let at = |pos, pressure, tilt, time_us: u64| StrokeSample { pos, pressure, tilt, time_ms: (time_us.saturating_sub(start_us) / 1000) as u32 };
        let samples = e
            .coalesced
            .iter()
            .map(|c| at(c.pos, c.pressure, c.tilt, c.time_us))
            .chain(std::iter::once(at(e.pos, e.pressure, e.tilt, e.time_us)))
            .collect();
        vec![Action::TxExecute(Command::StrokeSegment { doc, samples })]
    }

    fn finish(&mut self) -> Vec<Action> {
        let Some((doc, _)) = self.stroke.take() else { return vec![] };
        vec![Action::TxExecute(Command::StrokeEnd { doc }), Action::CommitTransaction]
    }

    fn abort(&mut self) -> Vec<Action> {
        if self.stroke.take().is_some() { vec![Action::AbortTransaction] } else { vec![] }
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> Vec<Action> {
        let Some(layer) = env.active_layer else { return vec![Action::Message("No active layer".into())] };
        let mypaint = Self::brush(env);
        // GIMP paints with the background colour when the brush erases.
        let color = if mypaint.settings.iter().any(|s| s.name == "eraser" && s.base > 0.5) { env.bg } else { env.fg };
        let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
            mode: Default::default(),
            dynamics: Default::default(),
            mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
            aspect_ratio: 0.0,
            angle: 0.0,
            brush: "round".into(),
            size: 1.0,
            hardness: 1.0,
            spacing: 0.1,
            opacity: 1.0,
            incremental: false,
            hard: false,
            color,
            erase: false,
        };
        self.stroke = Some((env.doc, e.time_us));
        let mut actions = vec![
            Action::BeginTransaction { label: LABEL.into() },
            Action::TxExecute(Command::MyPaintBegin { doc: env.doc, layer, brush, mypaint }),
        ];
        actions.extend(self.sample(e));
        actions
    }
}

impl Default for MyPaintTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for MyPaintTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.stroke.is_some()
    }

    fn option_defaults(&self, name: &str, value: &Value) -> Vec<(String, Value)> {
        match (name, value) {
            ("brush", Value::String(n)) => mypaint_brushes::get(n).map_or_else(Vec::new, |b| brush_values(&b)),
            _ => Vec::new(),
        }
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        let actions = match action {
            ControlAction::Commit => self.finish(),
            ControlAction::Halt => self.abort(),
        };
        ToolOutput { actions, ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let actions = match e.phase {
            PointerPhase::Down if self.stroke.is_none() => self.press(e, env),
            PointerPhase::Move => self.sample(e),
            PointerPhase::Up => self.finish(),
            PointerPhase::Cancel => self.abort(),
            PointerPhase::Down | PointerPhase::Hover => vec![],
        };
        ToolOutput { actions, cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.stroke.is_some() {
            return ToolOutput { actions: self.abort(), consumed: true, ..Default::default() };
        }
        ToolOutput::none()
    }
}
