//! Smudge, Blur / Sharpen and Dodge / Burn: a brush drag changes the pixels already there. One transaction from press to
//! release.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpsmudgetool.c` (shortcut S), `gimpconvolvetool.c` (Shift+U),
//! `gimpdodgeburntool.c` (Shift+D; holding the toggle modifier, Ctrl, swaps blur/sharpen and dodge/burn) and the option
//! defaults in `app/paint/gimpsmudgeoptions.c`, `gimpconvolveoptions.c`, `gimpdodgeburnoptions.c`. The pixels are painted
//! by the engine (`Command::RetouchBegin`).
//!
//! Mirror symmetry and the built-in dynamics (size, opacity, angle) work as with the paintbrush.
//! Pressing or releasing Ctrl during a stroke switches the type from the next dab on. Not aligned: no stabilizer and no
//! "Hard edge".

use gimp_engine::command::{BrushSettings, DodgeBurnRange, RetouchEffect, StrokeSample};
use gimp_engine::{Command, DocId, Value};

use super::options::retouch_options;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Mods, PointerEvent, PointerPhase, Shortcut, Tool,
    ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const SMUDGE: &str = "gimp:smudge";
pub const CONVOLVE: &str = "gimp:blur-sharpen";
pub const DODGE_BURN: &str = "gimp:dodge-burn";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Smudge,
    Convolve,
    DodgeBurn,
}

pub fn info(kind: Kind) -> ToolInfo {
    let shift = Mods { shift: true, ..Mods::default() };
    let (id, label, icon, key, mods) = match kind {
        Kind::Smudge => (SMUDGE, "Smudge", "smudge", 's', Mods::default()),
        Kind::Convolve => (CONVOLVE, "Blur / Sharpen", "blur", 'u', shift),
        Kind::DodgeBurn => (DODGE_BURN, "Dodge / Burn", "dodge", 'd', shift),
    };
    ToolInfo {
        id: ToolId::new(id),
        label: label.into(),
        group: "Paint".into(),
        icon: icon.into(),
        shortcut: Some(Shortcut { key: Key::Char(key), mods }),
        options: retouch_options(kind),
        traits: ToolTraits::default(),
    }
}

pub struct RetouchTool {
    info: ToolInfo,
    kind: Kind,
    /// The stroke in progress: document, start time and the effect the engine is using.
    stroke: Option<(DocId, u64)>,
    applied: Option<RetouchEffect>,
}

impl RetouchTool {
    pub fn new(kind: Kind) -> Self {
        Self { info: info(kind), kind, stroke: None, applied: None }
    }

    fn effect(&self, ctrl: bool, env: &ToolEnv) -> RetouchEffect {
        let float = |name: &str, default: f64| env.options.float(name).unwrap_or(default) as f32;
        let is = |name: &str, value: &str| matches!(env.options.get(name), Some(Value::String(v)) if v == value);
        match self.kind {
            Kind::Smudge => RetouchEffect::Smudge {
                rate: float("rate", 50.0),
                flow: float("flow", 0.0),
                no_erasing: matches!(env.options.get("no-erasing"), Some(Value::Bool(true))),
                sample_merged: matches!(env.options.get("sample-merged"), Some(Value::Bool(true))),
            },
            Kind::Convolve => {
                let rate = float("rate", 50.0);
                if is("type", "sharpen") != ctrl { RetouchEffect::Sharpen { rate } } else { RetouchEffect::Blur { rate } }
            }
            Kind::DodgeBurn => {
                let exposure = float("exposure", 50.0);
                let range = if is("range", "shadows") {
                    DodgeBurnRange::Shadows
                } else if is("range", "highlights") {
                    DodgeBurnRange::Highlights
                } else {
                    DodgeBurnRange::Midtones
                };
                if is("type", "burn") != ctrl {
                    RetouchEffect::Burn { range, exposure }
                } else {
                    RetouchEffect::Dodge { range, exposure }
                }
            }
        }
    }

    /// Tells the engine when the Ctrl key has changed what the stroke does.
    fn switch(&mut self, ctrl: bool, env: &ToolEnv) -> Option<Action> {
        let (doc, _) = self.stroke?;
        let effect = self.effect(ctrl, env);
        (self.applied != Some(effect)).then(|| {
            self.applied = Some(effect);
            Action::TxExecute(Command::RetouchSetEffect { doc, effect })
        })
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
        let float = |name: &str, default: f64| env.options.float(name).unwrap_or(default) as f32;
        let mut size = float("size", 20.0);
        if matches!(env.options.get("lock-to-view"), Some(Value::Bool(true))) {
            size = (size * e.image_per_screen).min(10_000.0);
        }
        let (jitter, force) = super::options::jitter_force(env.options);
        let dynamics = super::options::dynamics(env.options);
        // 只有塗抹會混入顏色(`gimp_smudge_motion`)。
        let ramp = matches!(self.kind, Kind::Smudge).then(|| super::options::color_ramp(dynamics, env)).flatten();
        let brush = BrushSettings { view_zoom: 1.0, fade: super::options::fade(env.options), expand: None,
            mode: Default::default(),
            dynamics,
            mirror: Default::default(), reflect: false, jitter, force, ramp,
            aspect_ratio: float("aspect-ratio", 0.0),
            angle: float("angle", 0.0),
            brush: match env.options.get("brush") {
                Some(Value::String(n)) => n.clone(),
                _ => "round".into(),
            },
            size,
            hardness: float("hardness", 0.5),
            spacing: float("spacing", 0.1),
            opacity: float("opacity", 1.0),
            incremental: matches!(env.options.get("incremental"), Some(Value::Bool(true))),
            hard: env.options.bool("hard") == Some(true),
            color: env.fg,
            erase: false,
        };
        let effect = self.effect(e.mods.ctrl, env);
        self.applied = Some(effect);
        let label = match effect {
            RetouchEffect::Smudge { .. } => "Smudge",
            RetouchEffect::Blur { .. } => "Blur",
            RetouchEffect::Sharpen { .. } => "Sharpen",
            RetouchEffect::Dodge { .. } => "Dodge",
            RetouchEffect::Burn { .. } => "Burn",
        };
        self.stroke = Some((env.doc, e.time_us));
        let mut actions = vec![
            Action::BeginTransaction { label: label.into() },
            Action::TxExecute(Command::RetouchBegin { doc: env.doc, layer, brush, effect }),
        ];
        actions.extend(self.sample(e));
        actions
    }
}

impl Tool for RetouchTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.stroke.is_some()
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
            PointerPhase::Move => {
                let mut actions: Vec<Action> = self.switch(e.mods.ctrl, env).into_iter().collect();
                actions.extend(self.sample(e));
                actions
            }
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
